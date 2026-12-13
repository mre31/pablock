//! Project detection, `.env` scanning, git remotes, sync status, save/restore.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

use crate::error::{Error, Result};
use crate::model::{MAX_ICON_BYTES, MAX_PATHS, Project, ProjectIcon};
use crate::vault::{Vault, validate_rel_path};

/// Files bigger than this are never treated as env files.
pub const MAX_FILE_SIZE: u64 = 1024 * 1024;
/// Maximum directory depth below the project root that is scanned.
pub const MAX_DEPTH: usize = 4;

const SKIP_DIRS: &[&str] = &[
    "node_modules", ".git", "dist", "build", "out", ".next", ".nuxt", ".turbo", ".venv", "venv",
    "vendor", "target", "coverage", ".cache",
];
const TEMPLATE_MARKERS: &[&str] = &[".example", ".sample", ".template", ".dist", ".defaults"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalFile {
    pub path: String,
    pub content: String,
}

#[derive(Clone, Debug)]
pub struct Detected {
    pub root: PathBuf,
    pub name: String,
    pub remote: Option<String>,
    pub files: Vec<LocalFile>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SyncState {
    /// Local file identical to the vault copy.
    Synced,
    /// Local file differs from the vault copy.
    Modified,
    /// In the vault but not on disk.
    MissingLocal,
    /// On disk but not in the vault.
    Untracked,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileStatus {
    pub path: String,
    pub state: SyncState,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RestoreReport {
    pub written: Vec<String>,
    pub skipped: Vec<String>,
    pub unchanged: Vec<String>,
}

fn canonical(dir: &Path) -> PathBuf {
    fs::canonicalize(dir).unwrap_or_else(|_| {
        if dir.is_absolute() {
            dir.to_path_buf()
        } else {
            std::env::current_dir().map(|c| c.join(dir)).unwrap_or_else(|_| dir.to_path_buf())
        }
    })
}

/// Walk up from `dir` to the first directory containing `.git` (dir or file);
/// falls back to `dir` itself. The result is canonicalized when possible.
pub fn find_root(dir: &Path) -> PathBuf {
    let dir = canonical(dir);
    dir.ancestors()
        .find(|a| fs::symlink_metadata(a.join(".git")).is_ok())
        .map(Path::to_path_buf)
        .unwrap_or(dir)
}

/// Resolve the git directory holding `config` for a work tree root.
fn git_config_path(root: &Path) -> Option<PathBuf> {
    let dot = root.join(".git");
    let meta = fs::metadata(&dot).ok()?;
    let gitdir = if meta.is_dir() {
        dot
    } else {
        // worktree / submodule: ".git" is a file "gitdir: <path>"
        let text = fs::read_to_string(&dot).ok()?;
        let line = text.lines().find_map(|l| l.trim().strip_prefix("gitdir:"))?.trim();
        let p = PathBuf::from(line);
        if p.is_absolute() { p } else { root.join(p) }
    };
    // linked worktrees keep the shared config in `commondir`
    let common = fs::read_to_string(gitdir.join("commondir"))
        .ok()
        .map(|c| {
            let p = PathBuf::from(c.trim());
            if p.is_absolute() { p } else { gitdir.join(p) }
        })
        .unwrap_or(gitdir);
    Some(common.join("config"))
}

/// Read the `origin` remote (else the first remote) from the repository at
/// `root`, normalized with [`normalize_remote`].
pub fn read_git_remote(root: &Path) -> Option<String> {
    let text = fs::read_to_string(git_config_path(root)?).ok()?;
    let mut remotes: Vec<(String, String)> = Vec::new();
    let mut current: Option<String> = None;
    for raw in text.lines() {
        let line = raw.trim();
        if line.starts_with('[') {
            current = line
                .strip_prefix('[')
                .and_then(|l| l.strip_suffix(']'))
                .and_then(|l| {
                    let l = l.trim();
                    let rest = l.strip_prefix("remote")?.trim();
                    Some(rest.trim_matches('"').to_string())
                })
                .filter(|n| !n.is_empty());
            continue;
        }
        let Some(name) = &current else { continue };
        if let Some((k, v)) = line.split_once('=')
            && k.trim().eq_ignore_ascii_case("url")
        {
            let v = v.trim().trim_matches('"').to_string();
            if !v.is_empty() && !remotes.iter().any(|(n, _)| n == name) {
                remotes.push((name.clone(), v));
            }
        }
    }
    let url = remotes
        .iter()
        .find(|(n, _)| n == "origin")
        .or_else(|| remotes.first())
        .map(|(_, u)| u.clone())?;
    let n = normalize_remote(&url);
    (!n.is_empty()).then_some(n)
}

/// Normalize a git remote URL to `host/path`: strips scheme, credentials and
/// port, converts scp syntax, drops `.git` and trailing slashes, lowercases
/// the host (path case is kept).
pub fn normalize_remote(url: &str) -> String {
    let url = url.trim();
    let (host, path): (String, String) = if let Some((_, rest)) = url.split_once("://") {
        let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
        let hostport = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
        let host = match hostport.rsplit_once(':') {
            Some((h, port)) if port.chars().all(|c| c.is_ascii_digit()) => h,
            _ => hostport,
        };
        (host.to_string(), path.to_string())
    } else if let Some((before, after)) = url.split_once(':')
        && !before.contains('/')
        && !before.is_empty()
        && !(before.len() == 1 && after.starts_with(['\\', '/']))
    {
        // scp-like: [user@]host:path
        let host = before.rsplit_once('@').map_or(before, |(_, h)| h);
        (host.to_string(), after.to_string())
    } else if url.starts_with('/') || url.starts_with('.') {
        (String::new(), url.to_string())
    } else {
        let (h, p) = url.split_once('/').unwrap_or((url, ""));
        (h.to_string(), p.to_string())
    };
    let mut path = path.trim_end_matches('/');
    if let Some(p) = path.strip_suffix(".git") {
        path = p.trim_end_matches('/');
    }
    let host = host.to_lowercase();
    if host.is_empty() {
        return path.to_string();
    }
    let path = path.trim_start_matches('/');
    if path.is_empty() { host } else { format!("{host}/{path}") }
}

/// Does this file name look like a real (non-template) env file?
pub fn is_env_file_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    let matches = lower == ".env" || lower.starts_with(".env.") || lower.ends_with(".env");
    matches && !TEMPLATE_MARKERS.iter().any(|m| lower.contains(m))
}

fn read_small_utf8(path: &Path) -> Option<String> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_file() || meta.len() > MAX_FILE_SIZE {
        return None;
    }
    String::from_utf8(fs::read(path).ok()?).ok()
}

/// Find env files below `root` (see crate docs for the exact rules).
pub fn scan_env_files(root: &Path) -> Vec<LocalFile> {
    fn walk(dir: &Path, rel: &str, depth: usize, out: &mut Vec<LocalFile>) {
        let Ok(rd) = fs::read_dir(dir) else { return };
        for entry in rd.flatten() {
            let Ok(name) = entry.file_name().into_string() else { continue };
            let Ok(ft) = entry.file_type() else { continue };
            let rel_path = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
            if ft.is_dir() {
                if depth < MAX_DEPTH && !SKIP_DIRS.contains(&name.as_str()) {
                    walk(&entry.path(), &rel_path, depth + 1, out);
                }
            } else if ft.is_file()
                && is_env_file_name(&name)
                && let Some(content) = read_small_utf8(&entry.path())
            {
                out.push(LocalFile { path: rel_path, content });
            }
        }
    }
    let mut out = Vec::new();
    walk(root, "", 0, &mut out);
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

pub fn detect_project(dir: &Path) -> Result<Detected> {
    if !dir.is_dir() {
        return Err(Error::Invalid(format!("not a directory: {}", dir.display())));
    }
    let root = find_root(dir);
    let name = root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "project".into());
    Ok(Detected { remote: read_git_remote(&root), files: scan_env_files(&root), root, name })
}

/// Compare a project's vault files with what is on disk under `root`.
pub fn sync_status(project: Option<&Project>, root: &Path) -> Vec<FileStatus> {
    let mut local: BTreeMap<String, String> =
        scan_env_files(root).into_iter().map(|f| (f.path, f.content)).collect();
    let mut out: BTreeMap<String, SyncState> = BTreeMap::new();
    if let Some(p) = project {
        for f in &p.files {
            let disk = local.remove(&f.path).or_else(|| {
                // tracked files are checked even if the scanner would skip them
                validate_rel_path(&f.path).ok()?;
                read_small_utf8(&root.join(&f.path))
            });
            let state = match disk {
                Some(c) if c == f.content => SyncState::Synced,
                Some(_) => SyncState::Modified,
                None => SyncState::MissingLocal,
            };
            out.insert(f.path.clone(), state);
        }
    }
    for path in local.into_keys() {
        out.insert(path, SyncState::Untracked);
    }
    out.into_iter().map(|(path, state)| FileStatus { path, state }).collect()
}

fn remember_path(p: &mut Project, root: &Path) {
    let s = root.to_string_lossy().into_owned();
    p.paths.retain(|x| *x != s);
    p.paths.insert(0, s);
    p.paths.truncate(MAX_PATHS);
}

/// Store the env files found in `dir` into the vault (memory only; call
/// `save()` afterwards). Returns the project id.
pub fn save_dir_to_vault(
    v: &mut Vault,
    dir: &Path,
    project_id: Option<&str>,
    only: Option<&[String]>,
) -> Result<String> {
    let det = detect_project(dir)?;
    let files: Vec<LocalFile> = match only {
        None => det.files.clone(),
        Some(list) => {
            let mut out = Vec::new();
            for want in list {
                validate_rel_path(want)?;
                let content = match det.files.iter().find(|f| &f.path == want) {
                    Some(f) => f.content.clone(),
                    None => read_small_utf8(&det.root.join(want)).ok_or_else(|| {
                        Error::NotFound(format!("{want} (no readable UTF-8 file ≤ 1 MiB in {})", det.root.display()))
                    })?,
                };
                out.push(LocalFile { path: want.clone(), content });
            }
            out
        }
    };

    let id = match project_id {
        Some(id) => {
            v.project(id).ok_or_else(|| Error::NotFound(id.to_string()))?;
            id.to_string()
        }
        None => match v.find_project_for_dir(&det.root) {
            Some(id) => id,
            None => {
                let name = v.unique_name(&det.name);
                v.create_project(&name)?
            }
        },
    };
    for f in &files {
        v.set_file(&id, &f.path, &f.content)?;
    }
    let p = v.project_mut(&id).ok_or_else(|| Error::NotFound(id.clone()))?;
    if let Some(r) = &det.remote
        && !p.remotes.contains(r)
    {
        p.remotes.push(r.clone());
    }
    remember_path(p, &det.root);
    refresh_icon(p, &det.root);
    Ok(id)
}

/// Make sure `rel`'s parent directories exist under `base` without ever
/// following a symlink, and return the target path.
fn prepare_target(base: &Path, rel: &str) -> Result<PathBuf> {
    let refuse = |what: &Path| {
        Err(Error::Invalid(format!("refusing to write through symlink {}", what.display())))
    };
    let rel_path = Path::new(rel);
    if rel_path.components().any(|c| !matches!(c, Component::Normal(_))) {
        return Err(Error::Invalid(format!("path escapes target directory: {rel}")));
    }
    let mut cur = base.to_path_buf();
    let comps: Vec<_> = rel_path.components().collect();
    for (i, c) in comps.iter().enumerate() {
        cur.push(c);
        let last = i + 1 == comps.len();
        match fs::symlink_metadata(&cur) {
            Ok(m) if m.file_type().is_symlink() => return refuse(&cur),
            Ok(m) if !last && !m.is_dir() => {
                return Err(Error::Invalid(format!("not a directory: {}", cur.display())));
            }
            Ok(m) if last && m.is_dir() => {
                return Err(Error::Invalid(format!("is a directory: {}", cur.display())));
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if !last {
                    fs::create_dir(&cur)?;
                }
            }
            Err(e) => return Err(e.into()),
        }
    }
    // defense in depth: the canonical parent must still live under base
    let parent = cur.parent().map(fs::canonicalize).transpose()?.unwrap_or_default();
    if !parent.starts_with(base) {
        return Err(Error::Invalid(format!("path escapes target directory: {rel}")));
    }
    Ok(cur)
}

/// Atomically write `content` to `target` with mode 0600.
fn write_file_0600(target: &Path, content: &str) -> Result<()> {
    let dir = target.parent().unwrap_or(Path::new("."));
    let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = dir.join(format!(".{name}.pablock-{}", uuid::Uuid::new_v4().simple()));
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let res = (|| -> std::io::Result<()> {
        let mut f = opts.open(&tmp)?;
        f.write_all(content.as_bytes())?;
        f.sync_all()?;
        fs::rename(&tmp, target)
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    Ok(res?)
}

/// Write the project's files into `dir` (memory-only change to the vault:
/// `dir` is remembered in `project.paths`; call `save()` afterwards).
pub fn restore_to_dir(
    v: &mut Vault,
    id: &str,
    dir: &Path,
    overwrite: bool,
    only: Option<&[String]>,
) -> Result<RestoreReport> {
    let base = fs::canonicalize(dir)
        .map_err(|e| Error::Invalid(format!("cannot use {}: {e}", dir.display())))?;
    if !base.is_dir() {
        return Err(Error::Invalid(format!("not a directory: {}", base.display())));
    }
    let project = v.project(id).ok_or_else(|| Error::NotFound(id.to_string()))?;
    let files: Vec<(String, String)> = match only {
        None => project.files.iter().map(|f| (f.path.clone(), f.content.clone())).collect(),
        Some(list) => list
            .iter()
            .map(|p| {
                project
                    .file(p)
                    .map(|f| (f.path.clone(), f.content.clone()))
                    .ok_or_else(|| Error::NotFound(format!("{}: {p}", project.name)))
            })
            .collect::<Result<_>>()?,
    };
    for (path, _) in &files {
        validate_rel_path(path)?;
    }

    let mut report = RestoreReport::default();
    for (path, content) in &files {
        let target = prepare_target(&base, path)?;
        match fs::symlink_metadata(&target) {
            Ok(_) => {
                let existing = fs::read(&target)?;
                if existing == content.as_bytes() {
                    report.unchanged.push(path.clone());
                    continue;
                }
                if !overwrite {
                    report.skipped.push(path.clone());
                    continue;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        write_file_0600(&target, content)?;
        report.written.push(path.clone());
    }

    let p = v.project_mut(id).ok_or_else(|| Error::NotFound(id.to_string()))?;
    remember_path(p, &base);
    refresh_icon(p, &base);
    Ok(report)
}

// ---------------------------------------------------------------- clone

/// URLs to try for a stored remote, in order. Remotes are kept as `host/path`,
/// so the transport is unknown: HTTPS first, then SSH.
pub fn clone_urls(remote: &str) -> Vec<String> {
    let r = normalize_remote(remote);
    if Path::new(&r).is_absolute() {
        return vec![remote.trim().to_string()];
    }
    match r.split_once('/') {
        Some((host, path)) if !host.is_empty() && !host.starts_with('-') && !path.is_empty() => {
            vec![format!("https://{host}/{path}.git"), format!("git@{host}:{path}.git")]
        }
        _ => Vec::new(),
    }
}

/// `git clone` the repository behind `remote` into `dest`, which must be missing
/// or empty. Never prompts: credentials come from the user's git / ssh setup.
pub fn clone_repo(remote: &str, dest: &Path) -> Result<()> {
    if !dest.is_absolute() {
        return Err(Error::Invalid(format!("not an absolute path: {}", dest.display())));
    }
    if fs::read_dir(dest).is_ok_and(|mut d| d.next().is_some()) {
        return Err(Error::Invalid(format!("folder is not empty: {}", dest.display())));
    }
    let mut errors = Vec::new();
    for url in clone_urls(remote) {
        let mut cmd = Command::new("git");
        cmd.args(["clone", "--quiet", "--"]).arg(&url).arg(dest);
        cmd.stdin(Stdio::null()).env("GIT_TERMINAL_PROMPT", "0");
        if std::env::var_os("GIT_SSH_COMMAND").is_none() {
            cmd.env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes");
        }
        let out = cmd.output().map_err(|e| Error::Invalid(format!("cannot run git: {e}")))?;
        if out.status.success() {
            return Ok(());
        }
        let err = String::from_utf8_lossy(&out.stderr);
        let line = err.lines().find(|l| l.starts_with("fatal:") || l.contains("denied")).unwrap_or("clone failed");
        errors.push(format!("{url}: {line}"));
    }
    if errors.is_empty() {
        errors.push(format!("cannot build a clone URL from \"{remote}\""));
    }
    Err(Error::Invalid(errors.join("\n")))
}

// ---------------------------------------------------------------- icons

/// Icon candidates relative to a project (or app) root, best first.
const ICON_CANDIDATES: &[&str] = &[
    // Next.js app router
    "app/icon.svg",
    "app/icon.png",
    "app/apple-icon.png",
    "app/favicon.ico",
    "src/app/icon.svg",
    "src/app/icon.png",
    "src/app/apple-icon.png",
    "src/app/favicon.ico",
    // classic public/ static dirs (Vite, CRA, Next pages, Astro, SvelteKit, Docusaurus…)
    "public/favicon.svg",
    "public/icon.svg",
    "public/logo.svg",
    "public/apple-touch-icon.png",
    "public/favicon.png",
    "public/icon.png",
    "public/logo.png",
    "public/favicon.ico",
    "static/favicon.svg",
    "static/favicon.png",
    "static/img/logo.svg",
    "static/favicon.ico",
    "src/assets/logo.svg",
    "src/assets/logo.png",
    "assets/icon.svg",
    "assets/icon.png",
    "assets/logo.svg",
    "assets/logo.png",
    "assets/favicon.ico",
    // desktop app projects
    "src-tauri/icons/128x128.png",
    "src-tauri/icons/icon.png",
    "build/icon.png",
    "resources/icon.png",
    // repo root
    "favicon.svg",
    "favicon.png",
    "favicon.ico",
    "icon.svg",
    "icon.png",
    "logo.svg",
    "logo.png",
    ".github/logo.svg",
    ".github/logo.png",
    "docs/logo.svg",
    "docs/logo.png",
];

/// Monorepo folders searched (one level deep) when the root has no icon.
const ICON_WORKSPACES: &[&str] = &["apps", "packages", "frontend", "web", "client", "site"];
/// Workspace member names that usually carry the product's favicon, best first.
const ICON_PREFERRED_MEMBERS: &[&str] = &[
    "web", "www", "site", "app", "frontend", "client", "storefront", "dashboard", "landing", "admin", "docs",
];

fn icon_mime(path: &str) -> Option<&'static str> {
    let ext = path.rsplit('.').next()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "png" => "image/png",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        _ => return None,
    })
}

/// Read an image file into a `ProjectIcon` (regular file, no symlink, ≤ `MAX_ICON_BYTES`).
pub fn load_icon_file(path: &Path, source: &str) -> Result<ProjectIcon> {
    use base64::Engine;
    let name = path.to_string_lossy();
    let mime = icon_mime(&name).ok_or_else(|| Error::Invalid(format!("unsupported image type: {name}")))?;
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() {
        return Err(Error::Invalid(format!("not a regular file: {name}")));
    }
    if meta.len() == 0 || meta.len() > MAX_ICON_BYTES {
        return Err(Error::Invalid(format!("icon must be between 1 byte and {} KiB", MAX_ICON_BYTES / 1024)));
    }
    let bytes = fs::read(path)?;
    Ok(ProjectIcon {
        mime: mime.to_string(),
        data: base64::engine::general_purpose::STANDARD.encode(bytes),
        source: source.to_string(),
    })
}

fn icon_in(base: &Path, prefix: &str) -> Option<ProjectIcon> {
    ICON_CANDIDATES.iter().find_map(|rel| {
        let full = base.join(rel);
        let source = if prefix.is_empty() { rel.to_string() } else { format!("{prefix}/{rel}") };
        load_icon_file(&full, &source).ok()
    })
}

/// Find the project's favicon / logo. Looks at the root first, then one level into
/// common monorepo folders (`apps/*`, `packages/*`, …), preferring web-facing members.
pub fn find_icon(root: &Path) -> Option<ProjectIcon> {
    if let Some(icon) = icon_in(root, "") {
        return Some(icon);
    }
    for ws in ICON_WORKSPACES {
        let dir = root.join(ws);
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        let mut members: Vec<String> = entries
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| !n.starts_with('.') && n != "node_modules")
            .collect();
        let rank = |n: &String| ICON_PREFERRED_MEMBERS.iter().position(|p| p == n).unwrap_or(usize::MAX);
        members.sort_by(|a, b| rank(a).cmp(&rank(b)).then(a.cmp(b)));
        for m in members {
            if let Some(icon) = icon_in(&dir.join(&m), &format!("{ws}/{m}")) {
                return Some(icon);
            }
        }
        // the workspace folder itself might be the app (e.g. `web/public/favicon.ico`)
        if let Some(icon) = icon_in(&dir, ws) {
            return Some(icon);
        }
    }
    None
}

/// Auto-detect the icon from `root` unless the user picked/removed it by hand.
/// Returns true if the stored icon changed. Does not bump `updated_at`.
pub fn refresh_icon(p: &mut Project, root: &Path) -> bool {
    if p.icon_locked {
        return false;
    }
    match find_icon(root) {
        Some(icon) if p.icon.as_ref() != Some(&icon) => {
            p.icon = Some(icon);
            true
        }
        _ => false,
    }
}
