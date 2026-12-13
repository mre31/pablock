//! Command-line interface: argument definitions and command implementations.

use std::collections::BTreeMap;
use std::io::{BufRead, IsTerminal, Read, Write};
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, anyhow, bail};
use chrono::{DateTime, Utc};
use clap::{Parser, Subcommand};
use zeroize::Zeroizing;

use pablock::envparse::parse_env;
use pablock::project::{self, SyncState};
use pablock::vault::{ProjectPatch, Vault, default_vault_path, vault_exists};
use pablock::{Error, Project};

const MIN_PASSWORD_LEN: usize = 8;

#[derive(Parser, Debug)]
#[command(
    name = "pablock",
    version,
    about = "Encrypted per-project vault for .env files",
    long_about = "pablock keeps every project's .env files in one encrypted vault, so deleting a \
                  cloned repo no longer deletes its secrets.\n\nTypical flow: before deleting a repo run \
                  `pablock save`; after cloning it again run `pablock restore`.",
    after_help = "Environment: PABLOCK_VAULT (vault path), PABLOCK_PASSWORD (non-interactive password), \
                  NO_COLOR.\nRun `pablock ui` for the desktop app."
)]
pub struct Cli {
    /// Read the vault password from the first line of stdin
    #[arg(long, global = true)]
    pub password_stdin: bool,

    #[command(subcommand)]
    pub cmd: Option<Cmd>,
}

#[derive(Subcommand, Debug)]
pub enum Cmd {
    /// Create a new vault
    Init,
    /// Show which project this directory belongs to and the state of each env file
    Status {
        /// Project directory (default: current directory)
        dir: Option<PathBuf>,
    },
    /// Store the env files of a directory in the vault
    #[command(alias = "push")]
    Save {
        /// Project directory (default: current directory)
        dir: Option<PathBuf>,
        /// Store into this project (name or id) instead of auto-detecting
        #[arg(short, long)]
        project: Option<String>,
        /// Only store these files (repeatable; relative to the project root)
        #[arg(long, value_name = "FILE")]
        only: Vec<String>,
    },
    /// Write a project's env files from the vault into a directory
    #[command(alias = "pull")]
    Restore {
        /// Target directory (default: current directory)
        dir: Option<PathBuf>,
        /// Restore this project (name or id) instead of auto-detecting
        #[arg(short, long)]
        project: Option<String>,
        /// Overwrite local files that differ from the vault
        #[arg(short, long)]
        force: bool,
        /// Only restore these files (repeatable)
        #[arg(long, value_name = "FILE")]
        only: Vec<String>,
    },
    /// Clone a project's git repository back and restore its env files
    Clone {
        project: String,
        /// Target directory (default: where the project was last seen)
        dir: Option<PathBuf>,
    },
    /// List projects in the vault
    #[command(alias = "ls")]
    List,
    /// Show a project, or print one file's content
    Show { project: String, file: Option<String> },
    /// Edit a file in $VISUAL/$EDITOR (temp copy in /dev/shm when available, 0600, deleted afterwards)
    Edit { project: String, file: Option<String> },
    /// Set a file's content from stdin or --from PATH
    Set {
        project: String,
        file: String,
        /// Read content from this file instead of stdin
        #[arg(long, value_name = "PATH")]
        from: Option<PathBuf>,
    },
    /// Delete a project or one of its files
    Rm {
        project: String,
        file: Option<String>,
        /// Do not ask for confirmation
        #[arg(short, long)]
        yes: bool,
    },
    /// Rename a project
    Rename { project: String, new_name: String },
    /// Show a file's previous versions, or restore one
    History {
        project: String,
        file: String,
        /// Make version N (as numbered in the listing) the current content
        #[arg(long, value_name = "N")]
        restore: Option<usize>,
    },
    /// Run a command with the project's variables injected (nothing is written to disk)
    Run {
        /// Project (name or id; default: detected from the current directory)
        #[arg(short, long)]
        project: Option<String>,
        /// Env file(s) to load, later ones override (default: .env then .env.local)
        #[arg(long, value_name = "FILE")]
        file: Vec<String>,
        /// Command and arguments (after `--`)
        #[arg(last = true, required = true, value_name = "CMD")]
        cmd: Vec<String>,
    },
    /// Change the vault password
    Passwd,
    /// Print the vault path
    Where,
    /// Open the desktop app
    Ui,
}

// ---------------------------------------------------------------------------
// styling

#[derive(Clone, Copy)]
struct Style {
    on: bool,
}

impl Style {
    fn stdout() -> Style {
        Style { on: std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none() }
    }
    fn stderr() -> Style {
        Style { on: std::io::stderr().is_terminal() && std::env::var_os("NO_COLOR").is_none() }
    }
    fn paint(&self, code: &str, s: impl std::fmt::Display) -> String {
        if self.on { format!("\x1b[{code}m{s}\x1b[0m") } else { s.to_string() }
    }
    fn bold(&self, s: impl std::fmt::Display) -> String {
        self.paint("1", s)
    }
    fn dim(&self, s: impl std::fmt::Display) -> String {
        self.paint("2", s)
    }
    fn red(&self, s: impl std::fmt::Display) -> String {
        self.paint("31", s)
    }
    fn green(&self, s: impl std::fmt::Display) -> String {
        self.paint("32", s)
    }
    fn yellow(&self, s: impl std::fmt::Display) -> String {
        self.paint("33", s)
    }
    fn cyan(&self, s: impl std::fmt::Display) -> String {
        self.paint("36", s)
    }
}

/// Print `pablock: <msg>` to stderr.
pub fn print_error(e: &anyhow::Error) {
    let s = Style::stderr();
    eprintln!("{} {e:#}", s.red(s.bold("pablock:")));
}

fn plural(n: usize, word: &str) -> String {
    if n == 1 { format!("{n} {word}") } else { format!("{n} {word}s") }
}

fn ago(t: DateTime<Utc>) -> String {
    let secs = (Utc::now() - t).num_seconds().max(0);
    match secs {
        0..=59 => "just now".into(),
        60..=3599 => format!("{}m ago", secs / 60),
        3600..=86_399 => format!("{}h ago", secs / 3600),
        86_400..=2_591_999 => format!("{}d ago", secs / 86_400),
        _ => t.format("%Y-%m-%d").to_string(),
    }
}

fn pad(s: &str, visible: usize, width: usize) -> String {
    format!("{s}{}", " ".repeat(width.saturating_sub(visible)))
}

// ---------------------------------------------------------------------------
// passwords & vault access

fn read_stdin_line() -> anyhow::Result<Zeroizing<String>> {
    let mut line = Zeroizing::new(String::new());
    std::io::stdin().lock().read_line(&mut line).context("reading password from stdin")?;
    let trimmed = Zeroizing::new(line.trim_end_matches(['\r', '\n']).to_string());
    Ok(trimmed)
}

fn prompt(msg: &str) -> anyhow::Result<Zeroizing<String>> {
    rpassword::prompt_password(msg)
        .map(Zeroizing::new)
        .map_err(|e| anyhow!("cannot read password ({e}); set PABLOCK_PASSWORD or use --password-stdin"))
}

fn env_password(var: &str) -> Option<Zeroizing<String>> {
    std::env::var(var).ok().filter(|s| !s.is_empty()).map(Zeroizing::new)
}

/// Ask for a new password (twice when interactive) and validate its length.
fn new_password(cli: &Cli, env_var: &str) -> anyhow::Result<Zeroizing<String>> {
    let pw = if let Some(pw) = env_password(env_var) {
        pw
    } else if cli.password_stdin {
        read_stdin_line()?
    } else {
        loop {
            let a = prompt("New vault password: ")?;
            if a.chars().count() < MIN_PASSWORD_LEN {
                eprintln!("password must be at least {MIN_PASSWORD_LEN} characters");
                continue;
            }
            let b = prompt("Repeat password: ")?;
            if *a != *b {
                eprintln!("passwords do not match, try again");
                continue;
            }
            break a;
        }
    };
    if pw.chars().count() < MIN_PASSWORD_LEN {
        bail!("password must be at least {MIN_PASSWORD_LEN} characters");
    }
    Ok(pw)
}

fn open_vault(cli: &Cli) -> anyhow::Result<Vault> {
    let path = default_vault_path();
    if !vault_exists(&path) {
        return Err(Error::NoVault(path).into());
    }
    if let Some(pw) = env_password("PABLOCK_PASSWORD") {
        return Ok(Vault::open(&path, &pw)?);
    }
    if cli.password_stdin {
        let pw = read_stdin_line()?;
        return Ok(Vault::open(&path, &pw)?);
    }
    for attempt in 1..=3 {
        let pw = prompt("Vault password: ")?;
        match Vault::open(&path, &pw) {
            Err(Error::BadPassword) if attempt < 3 => eprintln!("wrong password, try again"),
            r => return Ok(r?),
        }
    }
    unreachable!()
}

fn resolve_project(v: &Vault, name: &str) -> anyhow::Result<String> {
    if let Some(p) = v.find(name) {
        return Ok(p.id.clone());
    }
    let names: Vec<_> = v.summaries().into_iter().map(|s| s.name).collect();
    if names.is_empty() {
        bail!("no project named {name:?} — the vault is empty");
    }
    bail!("no project named {name:?} (known: {})", names.join(", "))
}

fn project<'a>(v: &'a Vault, id: &str) -> &'a Project {
    v.project(id).expect("resolved project exists")
}

fn cwd() -> anyhow::Result<PathBuf> {
    std::env::current_dir().context("cannot determine current directory")
}

/// Lexically clean a path (`.`/`..` resolution without touching the disk).
fn clean(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// Turn a user-supplied file argument into a root-relative POSIX path.
fn to_rel(root: &Path, arg: &str) -> String {
    let stripped = arg.trim_start_matches("./");
    if !Path::new(arg).is_absolute() && root.join(stripped).exists() {
        return stripped.to_string();
    }
    let abs = if Path::new(arg).is_absolute() {
        PathBuf::from(arg)
    } else {
        cwd().map(|c| clean(&c.join(arg))).unwrap_or_else(|_| PathBuf::from(arg))
    };
    match abs.strip_prefix(root) {
        Ok(rel) => rel.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/"),
        Err(_) => stripped.to_string(),
    }
}

fn confirm(question: &str) -> anyhow::Result<bool> {
    if !std::io::stdin().is_terminal() {
        bail!("refusing to delete without confirmation; pass -y");
    }
    eprint!("{question} [y/N] ");
    std::io::stderr().flush().ok();
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    Ok(matches!(line.trim().to_lowercase().as_str(), "y" | "yes"))
}

// ---------------------------------------------------------------------------
// commands

pub fn run(cli: Cli) -> anyhow::Result<i32> {
    let Some(cmd) = &cli.cmd else { return Ok(0) };
    match cmd {
        Cmd::Init => cmd_init(&cli),
        Cmd::Status { dir } => cmd_status(&cli, dir.as_deref()),
        Cmd::Save { dir, project, only } => cmd_save(&cli, dir.as_deref(), project.as_deref(), only),
        Cmd::Restore { dir, project, force, only } => {
            cmd_restore(&cli, dir.as_deref(), project.as_deref(), *force, only)
        }
        Cmd::Clone { project, dir } => cmd_clone(&cli, project, dir.as_deref()),
        Cmd::List => cmd_list(&cli),
        Cmd::Show { project, file } => cmd_show(&cli, project, file.as_deref()),
        Cmd::Edit { project, file } => cmd_edit(&cli, project, file.as_deref()),
        Cmd::Set { project, file, from } => cmd_set(&cli, project, file, from.as_deref()),
        Cmd::Rm { project, file, yes } => cmd_rm(&cli, project, file.as_deref(), *yes),
        Cmd::Rename { project, new_name } => cmd_rename(&cli, project, new_name),
        Cmd::History { project, file, restore } => cmd_history(&cli, project, file, *restore),
        Cmd::Run { project, file, cmd } => cmd_run(&cli, project.as_deref(), file, cmd),
        Cmd::Passwd => cmd_passwd(&cli),
        Cmd::Where => cmd_where(),
        Cmd::Ui => unreachable!("handled in main"),
    }
}

fn cmd_init(cli: &Cli) -> anyhow::Result<i32> {
    let s = Style::stdout();
    let path = default_vault_path();
    if path.exists() {
        bail!("a vault already exists at {} (use `pablock passwd` to change its password)", path.display());
    }
    let pw = new_password(cli, "PABLOCK_PASSWORD")?;
    Vault::create(&path, &pw)?;
    println!("{} vault created at {}", s.green("✓"), s.bold(path.display()));
    println!("{}", s.dim("next: cd into a project and run `pablock save`"));
    println!(
        "{}",
        s.yellow("note: there is no password recovery — if you forget it, the vault cannot be decrypted")
    );
    Ok(0)
}

fn state_marker(s: Style, st: SyncState) -> (String, &'static str) {
    match st {
        SyncState::Synced => (s.green("●"), "synced"),
        SyncState::Modified => (s.yellow("~"), "modified"),
        SyncState::MissingLocal => (s.cyan("↓"), "missing locally"),
        SyncState::Untracked => (s.red("+"), "untracked"),
    }
}

fn cmd_status(cli: &Cli, dir: Option<&Path>) -> anyhow::Result<i32> {
    let s = Style::stdout();
    let dir = match dir {
        Some(d) => d.to_path_buf(),
        None => cwd()?,
    };
    if !dir.is_dir() {
        bail!("not a directory: {}", dir.display());
    }
    let v = open_vault(cli)?;
    let root = project::find_root(&dir);
    let remote = project::read_git_remote(&root);
    let id = v.find_project_for_dir(&root);
    let proj = id.as_deref().and_then(|id| v.project(id));

    match proj {
        Some(p) => {
            let remote = p.remotes.first().map(|r| format!("  {}", s.dim(r))).unwrap_or_default();
            println!("{} {}{remote}", s.dim("project"), s.bold(&p.name));
        }
        None => {
            let r = remote.as_deref().map(|r| format!(" (remote {r})")).unwrap_or_default();
            println!("{} {}", s.dim("project"), s.yellow(format!("not in vault yet{r}")));
        }
    }
    println!("{} {}", s.dim("root   "), root.display());

    let statuses = project::sync_status(proj, &root);
    if statuses.is_empty() {
        println!("\n  {}", s.dim("no env files here or in the vault"));
        return Ok(0);
    }
    println!();
    let width = statuses.iter().map(|f| f.path.chars().count()).max().unwrap_or(0);
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for f in &statuses {
        let (mark, label) = state_marker(s, f.state);
        *counts.entry(label).or_default() += 1;
        println!("  {mark} {}  {}", pad(&f.path, f.path.chars().count(), width), s.dim(label));
    }
    let n = |k: &str| counts.get(k).copied().unwrap_or(0);
    let mut hints = Vec::new();
    if n("untracked") > 0 {
        hints.push(format!("run `pablock save` to store {}", plural(n("untracked"), "untracked file")));
    }
    if n("modified") > 0 {
        hints.push(format!(
            "{} changed locally: `pablock save` updates the vault, `pablock restore -f` overwrites local",
            plural(n("modified"), "file")
        ));
    }
    if n("missing locally") > 0 {
        hints.push(format!("run `pablock restore` to write {}", plural(n("missing locally"), "missing file")));
    }
    println!();
    if hints.is_empty() {
        println!("{} everything is in sync", s.green("✓"));
    } else {
        for h in hints {
            println!("{} {}", s.dim("hint:"), h);
        }
    }
    Ok(0)
}

fn cmd_save(cli: &Cli, dir: Option<&Path>, proj: Option<&str>, only: &[String]) -> anyhow::Result<i32> {
    let s = Style::stdout();
    let dir = match dir {
        Some(d) => d.to_path_buf(),
        None => cwd()?,
    };
    let det = project::detect_project(&dir)?;
    let only: Vec<String> = only.iter().map(|o| to_rel(&det.root, o)).collect();
    if only.is_empty() && det.files.is_empty() {
        println!("{} no env files found in {}", s.yellow("!"), det.root.display());
        println!("{}", s.dim("looked for .env, .env.*, *.env (templates like .env.example are ignored)"));
        return Ok(0);
    }
    let mut v = open_vault(cli)?;
    let pid = match proj {
        Some(p) => Some(resolve_project(&v, p)?),
        None => None,
    };
    let before_id = pid.clone().or_else(|| v.find_project_for_dir(&det.root));
    let before: BTreeMap<String, String> = before_id
        .as_deref()
        .and_then(|id| v.project(id))
        .map(|p| p.files.iter().map(|f| (f.path.clone(), f.content.clone())).collect())
        .unwrap_or_default();
    let only_opt = (!only.is_empty()).then_some(only.as_slice());
    let id = project::save_dir_to_vault(&mut v, &det.root, pid.as_deref(), only_opt)?;
    v.save()?;

    let p = project(&v, &id);
    let files: Vec<String> = if only.is_empty() { det.files.iter().map(|f| f.path.clone()).collect() } else { only };
    let (mut new, mut upd, mut same) = (0, 0, 0);
    let width = files.iter().map(|f| f.chars().count()).max().unwrap_or(0);
    let created = before_id.is_none();
    println!(
        "{} {} {}",
        s.green("✓"),
        if created { "created project" } else { "saved to" },
        s.bold(&p.name)
    );
    for f in &files {
        let cur = p.file(f).map(|x| x.content.as_str());
        let (mark, label) = match before.get(f) {
            None => {
                new += 1;
                (s.green("+"), "new")
            }
            Some(old) if Some(old.as_str()) != cur => {
                upd += 1;
                (s.yellow("~"), "updated")
            }
            Some(_) => {
                same += 1;
                (s.dim("●"), "unchanged")
            }
        };
        println!("  {mark} {}  {}", pad(f, f.chars().count(), width), s.dim(label));
    }
    println!(
        "{}",
        s.dim(format!("{} · {new} new, {upd} updated, {same} unchanged", plural(files.len(), "file")))
    );
    Ok(0)
}

fn cmd_restore(
    cli: &Cli,
    dir: Option<&Path>,
    proj: Option<&str>,
    force: bool,
    only: &[String],
) -> anyhow::Result<i32> {
    let s = Style::stdout();
    let dir = match dir {
        Some(d) => d.to_path_buf(),
        None => cwd()?,
    };
    if !dir.is_dir() {
        bail!("not a directory: {}", dir.display());
    }
    let root = project::find_root(&dir);
    let mut v = open_vault(cli)?;
    let id = match proj {
        Some(p) => resolve_project(&v, p)?,
        None => match v.find_project_for_dir(&root) {
            Some(id) => id,
            None => {
                let remote = project::read_git_remote(&root)
                    .map(|r| format!(" (remote {r})"))
                    .unwrap_or_else(|| " (no git remote)".into());
                bail!(
                    "no vault project matches {}{remote} — pick one with `-p NAME` (see `pablock list`)",
                    root.display()
                );
            }
        },
    };
    let only: Vec<String> = only.iter().map(|o| o.trim_start_matches("./").to_string()).collect();
    let only_opt = (!only.is_empty()).then_some(only.as_slice());
    let report = project::restore_to_dir(&mut v, &id, &root, force, only_opt)?;
    if let Err(e) = v.save() {
        eprintln!("{} could not record the path in the vault: {e}", Style::stderr().yellow("warning:"));
    }
    let p = project(&v, &id);
    println!("{} restored {} into {}", s.green("✓"), s.bold(&p.name), root.display());
    let all: Vec<&String> = report.written.iter().chain(&report.unchanged).chain(&report.skipped).collect();
    let width = all.iter().map(|f| f.chars().count()).max().unwrap_or(0);
    for f in &report.written {
        println!("  {} {}  {}", s.green("↓"), pad(f, f.chars().count(), width), s.dim("written"));
    }
    for f in &report.unchanged {
        println!("  {} {}  {}", s.dim("●"), pad(f, f.chars().count(), width), s.dim("unchanged"));
    }
    for f in &report.skipped {
        println!("  {} {}  {}", s.yellow("!"), pad(f, f.chars().count(), width), s.yellow("differs locally — skipped"));
    }
    if !report.skipped.is_empty() {
        println!(
            "{} {} kept; use `pablock restore -f` to overwrite (or `pablock save` to keep the local version)",
            s.dim("hint:"),
            plural(report.skipped.len(), "local file")
        );
    }
    if all.is_empty() {
        println!("  {}", s.dim("project has no files"));
    }
    Ok(0)
}

fn cmd_clone(cli: &Cli, proj: &str, dir: Option<&Path>) -> anyhow::Result<i32> {
    let s = Style::stdout();
    let mut v = open_vault(cli)?;
    let id = resolve_project(&v, proj)?;
    let p = project(&v, &id);
    let Some(remote) = p.remotes.first().cloned() else {
        bail!("{} has no git remote", p.name);
    };
    let dest = match dir {
        Some(d) => clean(&cwd()?.join(d)),
        None => match p.paths.iter().map(PathBuf::from).find(|d| d.is_absolute()) {
            Some(d) => d,
            None => bail!("no known folder for {} — pass one: `pablock clone {proj} DIR`", p.name),
        },
    };
    println!("cloning {remote} into {}", dest.display());
    project::clone_repo(&remote, &dest)?;
    // the vault copy wins over anything committed in the repository
    let report = project::restore_to_dir(&mut v, &id, &dest, true, None)?;
    v.save()?;
    println!("{} restored {}", s.green("✓"), plural(report.written.len() + report.unchanged.len(), "file"));
    Ok(0)
}

fn cmd_list(cli: &Cli) -> anyhow::Result<i32> {
    let s = Style::stdout();
    let v = open_vault(cli)?;
    let sums = v.summaries();
    if sums.is_empty() {
        println!("{}", s.dim("vault is empty — run `pablock save` inside a project"));
        return Ok(0);
    }
    let rows: Vec<[String; 4]> = sums
        .iter()
        .map(|p| {
            let remote = match p.remotes.len() {
                0 => "—".to_string(),
                1 => p.remotes[0].clone(),
                n => format!("{} (+{})", p.remotes[0], n - 1),
            };
            [p.name.clone(), p.file_count.to_string(), remote, ago(p.updated_at)]
        })
        .collect();
    let headers = ["NAME", "FILES", "REMOTE", "UPDATED"];
    let mut w = headers.map(|h| h.chars().count());
    for r in &rows {
        for (i, c) in r.iter().enumerate() {
            w[i] = w[i].max(c.chars().count());
        }
    }
    let line: Vec<String> = headers.iter().enumerate().map(|(i, h)| pad(h, h.chars().count(), w[i])).collect();
    println!("{}", s.dim(line.join("  ").trim_end()));
    for r in &rows {
        let n = r[1].chars().count();
        println!(
            "{}  {}{}  {}  {}",
            s.bold(pad(&r[0], r[0].chars().count(), w[0])),
            " ".repeat(w[1] - n),
            r[1],
            pad(&r[2], r[2].chars().count(), w[2]),
            s.dim(&r[3])
        );
    }
    Ok(0)
}

fn pick_file(p: &Project, file: Option<&str>) -> anyhow::Result<String> {
    if let Some(f) = file {
        return Ok(f.trim_start_matches("./").to_string());
    }
    match p.files.len() {
        0 => bail!("project {} has no files; name one explicitly", p.name),
        1 => Ok(p.files[0].path.clone()),
        _ => {
            let names: Vec<_> = p.files.iter().map(|f| f.path.as_str()).collect();
            bail!("project {} has several files, pick one: {}", p.name, names.join(", "))
        }
    }
}

fn cmd_show(cli: &Cli, proj: &str, file: Option<&str>) -> anyhow::Result<i32> {
    let s = Style::stdout();
    let v = open_vault(cli)?;
    let id = resolve_project(&v, proj)?;
    let p = project(&v, &id);
    if let Some(f) = file {
        let f = f.trim_start_matches("./");
        let ef = p.file(f).ok_or_else(|| Error::NotFound(format!("{}: {f}", p.name)))?;
        print!("{}", ef.content);
        if !ef.content.is_empty() && !ef.content.ends_with('\n') && std::io::stdout().is_terminal() {
            println!();
        }
        return Ok(0);
    }
    println!("{}", s.bold(&p.name));
    println!("{} {}", s.dim("id      "), p.id);
    for r in &p.remotes {
        println!("{} {}", s.dim("remote  "), r);
    }
    for path in &p.paths {
        println!("{} {}", s.dim("path    "), path);
    }
    println!("{} {}", s.dim("updated "), ago(p.updated_at));
    if !p.notes.trim().is_empty() {
        println!("{} {}", s.dim("notes   "), p.notes.trim());
    }
    println!();
    if p.files.is_empty() {
        println!("  {}", s.dim("no files"));
    }
    let width = p.files.iter().map(|f| f.path.chars().count()).max().unwrap_or(0);
    for f in &p.files {
        let keys = parse_env(&f.content).len();
        let hist = if f.history.is_empty() { String::new() } else { format!(", {}", plural(f.history.len(), "version")) };
        println!(
            "  {}  {}",
            pad(&f.path, f.path.chars().count(), width),
            s.dim(format!("{}, {} B{hist}, {}", plural(keys, "key"), f.content.len(), ago(f.updated_at)))
        );
    }
    Ok(0)
}

fn split_command(cmd: &str) -> Vec<String> {
    cmd.split_whitespace().map(str::to_string).collect()
}

fn find_in_path(bin: &str) -> bool {
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).any(|d| d.join(bin).is_file()))
        .unwrap_or(false)
}

fn editor_command() -> Vec<String> {
    for var in ["VISUAL", "EDITOR"] {
        if let Ok(e) = std::env::var(var) {
            let parts = split_command(&e);
            if !parts.is_empty() {
                return parts;
            }
        }
    }
    if find_in_path("nano") { vec!["nano".into()] } else { vec!["vi".into()] }
}

fn cmd_edit(cli: &Cli, proj: &str, file: Option<&str>) -> anyhow::Result<i32> {
    let s = Style::stdout();
    let mut v = open_vault(cli)?;
    let id = resolve_project(&v, proj)?;
    let path = pick_file(project(&v, &id), file)?;
    pablock::vault::validate_rel_path(&path)?;
    let original = project(&v, &id).file(&path).map(|f| f.content.clone()).unwrap_or_default();

    let shm = Path::new("/dev/shm");
    let tmp_dir = if shm.is_dir() { shm.to_path_buf() } else { std::env::temp_dir() };
    let base = path.rsplit('/').next().unwrap_or("env").to_string();
    // NamedTempFile is created 0600 and removed on drop (also on error paths)
    let mut tmp = tempfile::Builder::new()
        .prefix("pablock-")
        .suffix(&format!("-{base}"))
        .tempfile_in(&tmp_dir)
        .with_context(|| format!("cannot create temp file in {}", tmp_dir.display()))?;
    tmp.write_all(original.as_bytes())?;
    tmp.flush()?;

    let editor = editor_command();
    let status = std::process::Command::new(&editor[0])
        .args(&editor[1..])
        .arg(tmp.path())
        .status()
        .with_context(|| format!("cannot start editor `{}` (set $VISUAL or $EDITOR)", editor[0]));
    let edited = status.and_then(|st| {
        if !st.success() {
            bail!("editor exited with {st}; nothing saved");
        }
        let bytes = std::fs::read(tmp.path())?;
        String::from_utf8(bytes).map_err(|_| anyhow!("edited file is not valid UTF-8; nothing saved"))
    });
    // wipe before unlinking, in case the temp dir is disk-backed
    if let Ok(mut f) = std::fs::OpenOptions::new().write(true).open(tmp.path()) {
        let len = f.metadata().map(|m| m.len()).unwrap_or(0) as usize;
        let _ = f.write_all(&vec![0u8; len]);
        let _ = f.sync_all();
    }
    drop(tmp);
    let edited = Zeroizing::new(edited?);

    if *edited == original {
        println!("{}", s.dim("no changes"));
        return Ok(0);
    }
    v.set_file(&id, &path, &edited)?;
    v.save()?;
    println!("{} saved {} in {}", s.green("✓"), s.bold(&path), project(&v, &id).name);
    Ok(0)
}

fn cmd_set(cli: &Cli, proj: &str, file: &str, from: Option<&Path>) -> anyhow::Result<i32> {
    let s = Style::stdout();
    let mut v = open_vault(cli)?;
    let id = resolve_project(&v, proj)?;
    let content = match from {
        Some(p) => std::fs::read_to_string(p).with_context(|| format!("cannot read {}", p.display()))?,
        None => {
            if std::io::stdin().is_terminal() {
                eprintln!("{}", Style::stderr().dim("reading content from stdin, end with Ctrl-D"));
            }
            let mut buf = String::new();
            std::io::stdin().read_to_string(&mut buf).context("reading stdin")?;
            buf
        }
    };
    let content = Zeroizing::new(content);
    let file = file.trim_start_matches("./");
    let existed = project(&v, &id).file(file).map(|f| f.content == *content);
    v.set_file(&id, file, &content)?;
    v.save()?;
    let what = match existed {
        None => "created",
        Some(true) => "unchanged",
        Some(false) => "updated",
    };
    println!("{} {} {} in {}", s.green("✓"), what, s.bold(file), project(&v, &id).name);
    Ok(0)
}

fn cmd_rm(cli: &Cli, proj: &str, file: Option<&str>, yes: bool) -> anyhow::Result<i32> {
    let s = Style::stdout();
    let mut v = open_vault(cli)?;
    let id = resolve_project(&v, proj)?;
    let name = project(&v, &id).name.clone();
    match file {
        Some(f) => {
            let f = f.trim_start_matches("./");
            if project(&v, &id).file(f).is_none() {
                return Err(Error::NotFound(format!("{name}: {f}")).into());
            }
            if !yes && !confirm(&format!("Delete {f} from {name}?"))? {
                println!("{}", s.dim("aborted"));
                return Ok(1);
            }
            v.delete_file(&id, f)?;
            v.save()?;
            println!("{} deleted {} from {}", s.green("✓"), s.bold(f), name);
        }
        None => {
            let n = project(&v, &id).files.len();
            if !yes && !confirm(&format!("Delete project {name} and its {}?", plural(n, "file")))? {
                println!("{}", s.dim("aborted"));
                return Ok(1);
            }
            v.delete_project(&id)?;
            v.save()?;
            println!("{} deleted project {}", s.green("✓"), s.bold(&name));
        }
    }
    Ok(0)
}

fn cmd_rename(cli: &Cli, proj: &str, new_name: &str) -> anyhow::Result<i32> {
    let s = Style::stdout();
    let mut v = open_vault(cli)?;
    let id = resolve_project(&v, proj)?;
    let old = project(&v, &id).name.clone();
    v.update_project(&id, ProjectPatch { name: Some(new_name.to_string()), ..Default::default() })?;
    v.save()?;
    println!("{} renamed {} → {}", s.green("✓"), old, s.bold(new_name.trim()));
    Ok(0)
}

/// "+2 −1 ~1" key-level difference from `old` to `new`.
fn key_diff(old: &str, new: &str) -> String {
    let a: BTreeMap<_, _> = parse_env(old).into_iter().collect();
    let b: BTreeMap<_, _> = parse_env(new).into_iter().collect();
    let added = b.keys().filter(|k| !a.contains_key(*k)).count();
    let removed = a.keys().filter(|k| !b.contains_key(*k)).count();
    let changed = b.iter().filter(|(k, v)| a.get(*k).is_some_and(|o| o != *v)).count();
    if added + removed + changed == 0 {
        return "same keys/values (formatting only)".into();
    }
    let mut parts = Vec::new();
    if added > 0 {
        parts.push(format!("+{added} added"));
    }
    if removed > 0 {
        parts.push(format!("−{removed} removed"));
    }
    if changed > 0 {
        parts.push(format!("~{changed} changed"));
    }
    format!("{} (current vs this version)", parts.join(", "))
}

fn cmd_history(cli: &Cli, proj: &str, file: &str, restore: Option<usize>) -> anyhow::Result<i32> {
    let s = Style::stdout();
    let mut v = open_vault(cli)?;
    let id = resolve_project(&v, proj)?;
    let file = file.trim_start_matches("./");
    let pname = project(&v, &id).name.clone();
    let ef = project(&v, &id).file(file).ok_or_else(|| Error::NotFound(format!("{pname}: {file}")))?;

    if let Some(n) = restore {
        if n == 0 || n > ef.history.len() {
            bail!("no version #{n} (this file has {})", plural(ef.history.len(), "older version"));
        }
        v.restore_version(&id, file, n - 1)?;
        v.save()?;
        println!("{} restored version #{n} of {} in {}", s.green("✓"), s.bold(file), pname);
        println!("{}", s.dim("the replaced content was kept as version #1"));
        return Ok(0);
    }

    println!("{} {}", s.bold(format!("{pname}: {file}")), s.dim(format!("({})", plural(parse_env(&ef.content).len(), "key"))));
    println!(
        "  {}  {}  {}",
        s.green("current"),
        ef.updated_at.format("%Y-%m-%d %H:%M"),
        s.dim(ago(ef.updated_at))
    );
    if ef.history.is_empty() {
        println!("  {}", s.dim("no older versions"));
        return Ok(0);
    }
    for (i, ver) in ef.history.iter().enumerate() {
        println!(
            "  {}  {}  {}",
            pad(&format!("#{}", i + 1), format!("#{}", i + 1).chars().count(), 7),
            ver.saved_at.format("%Y-%m-%d %H:%M"),
            s.dim(key_diff(&ver.content, &ef.content))
        );
    }
    println!("{} pablock history {} {} --restore N", s.dim("restore with:"), shell_quote(&pname), file);
    Ok(0)
}

fn shell_quote(s: &str) -> String {
    if s.chars().all(|c| c.is_ascii_alphanumeric() || "-_./".contains(c)) {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

fn cmd_run(cli: &Cli, proj: Option<&str>, files: &[String], cmd: &[String]) -> anyhow::Result<i32> {
    let v = open_vault(cli)?;
    let id = match proj {
        Some(p) => resolve_project(&v, p)?,
        None => {
            let here = cwd()?;
            v.find_project_for_dir(&here).ok_or_else(|| {
                anyhow!("no vault project matches {} — pass `-p NAME`", project::find_root(&here).display())
            })?
        }
    };
    let p = project(&v, &id);
    let chosen: Vec<String> = if !files.is_empty() {
        files.iter().map(|f| f.trim_start_matches("./").to_string()).collect()
    } else {
        let defaults: Vec<String> =
            [".env", ".env.local"].iter().filter(|f| p.file(f).is_some()).map(|f| f.to_string()).collect();
        if !defaults.is_empty() {
            defaults
        } else if p.files.len() == 1 {
            vec![p.files[0].path.clone()]
        } else {
            let names: Vec<_> = p.files.iter().map(|f| f.path.as_str()).collect();
            bail!("no .env in {}; choose with --file (available: {})", p.name, names.join(", "));
        }
    };
    let mut vars: Vec<(String, String)> = Vec::new();
    for f in &chosen {
        let ef = p.file(f).ok_or_else(|| Error::NotFound(format!("{}: {f}", p.name)))?;
        for (k, val) in parse_env(&ef.content) {
            match vars.iter_mut().find(|(x, _)| *x == k) {
                Some(slot) => slot.1 = val,
                None => vars.push((k, val)),
            }
        }
    }
    if std::io::stderr().is_terminal() {
        let s = Style::stderr();
        eprintln!("{}", s.dim(format!("pablock: {} from {} ({})", plural(vars.len(), "var"), p.name, chosen.join(", "))));
    }
    let status = std::process::Command::new(&cmd[0])
        .args(&cmd[1..])
        .envs(vars.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .status();
    drop(vars);
    let status = match status {
        Ok(st) => st,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => bail!("command not found: {}", cmd[0]),
        Err(e) => bail!("cannot run {}: {e}", cmd[0]),
    };
    if let Some(code) = status.code() {
        return Ok(code);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = status.signal() {
            return Ok(128 + sig);
        }
    }
    Ok(1)
}

fn cmd_passwd(cli: &Cli) -> anyhow::Result<i32> {
    let s = Style::stdout();
    let mut v = open_vault(cli)?;
    let pw = new_password(cli, "PABLOCK_NEW_PASSWORD")?;
    v.change_password(&pw)?;
    println!("{} password changed", s.green("✓"));
    println!("{}", s.dim("note: vault.pablock.bak still opens with the previous password until the next save"));
    Ok(0)
}

fn cmd_where() -> anyhow::Result<i32> {
    let path = default_vault_path();
    println!("{}", path.display());
    if !vault_exists(&path) {
        let s = Style::stderr();
        eprintln!("{}", s.dim("(no vault there yet — run `pablock init`)"));
    }
    Ok(0)
}
