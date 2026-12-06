# pablock — architecture contract (Rust)

pablock keeps every project's `.env*` files in one encrypted vault on the user's
machine, so deleting a cloned repo no longer deletes its secrets. Re-clone,
run `pablock restore` (or click Restore), files come back.

One crate, one binary. **No webview** (no Electron/Tauri). GUI is native egui (eframe 0.38, glow).

```
src/lib.rs        pub mod error, crypto, model, vault, project, envparse; re-exports
src/error.rs      Error enum
src/crypto.rs     Argon2id + XChaCha20-Poly1305
src/model.rs      serde data types
src/vault.rs      Vault (file I/O, CRUD, conflict detection)
src/project.rs    detection, scan, git remote, sync status, save/restore dir
src/envparse.rs   dotenv parser
src/main.rs       clap CLI entry; `mod cli; mod gui;` — `pablock ui` → gui::run()
src/cli.rs        command implementations
src/gui/          (owned by the GUI author — CLI side only calls `gui::run() -> anyhow::Result<()>`)
tests/            integration tests for core
```

Running `pablock` with **no arguments**: if stdin is not a TTY (launched from a .desktop file) → open GUI; else print help.

## Vault file

- Path: `$PABLOCK_VAULT` if set, else `dirs::data_dir()/pablock/vault.pablock`
  (Linux `~/.local/share/pablock/vault.pablock`).
- Dir 0700, file 0600 (unix). Atomic write: `vault.pablock.tmp` → fsync → rename; previous file copied to `vault.pablock.bak` first.
- Format:

```json
{
  "format": "pablock-vault",
  "version": 1,
  "kdf":    { "alg": "argon2id", "salt": "<b64 16B>", "m_kib": 65536, "t": 3, "p": 1 },
  "cipher": "xchacha20poly1305",
  "nonce":  "<b64 24B>",
  "ct":     "<b64>"
}
```

- key = Argon2id(password, salt) → 32 bytes, held in `zeroize::Zeroizing`. AAD = `b"pablock-vault-v1"`.
  Fresh random nonce every save. AEAD failure ⇒ `Error::BadPassword`. Unparseable outer JSON ⇒ `Error::Corrupt`.
- Test-only env override `PABLOCK_KDF_FAST=1` → m_kib=1024, t=1 (written into the file's kdf params, so files stay self-describing).
- `change_password` = new salt + new key + save.

## Data model (`src/model.rs`, all `Serialize, Deserialize, Clone, Debug`)

```rust
pub struct Payload  { pub projects: Vec<Project>, #[serde(default)] pub settings: Settings }
pub struct Settings { pub auto_lock_minutes: u32 }            // Default: 10 (0 = never)
pub struct Project {
    pub id: String,                      // uuid v4
    pub name: String,
    pub remotes: Vec<String>,            // normalized: "github.com/acme/web"
    pub paths: Vec<String>,              // absolute dirs, most recent first, max 5, dedup
    #[serde(default)] pub notes: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub files: Vec<EnvFile>,             // sorted by path
}
pub struct EnvFile {
    pub path: String,                    // relative POSIX path: ".env", "apps/web/.env.local"
    pub content: String,
    pub updated_at: DateTime<Utc>,
    #[serde(default)] pub history: Vec<Version>,   // newest first, max 20
}
pub struct Version { pub content: String, pub saved_at: DateTime<Utc> }
pub struct ProjectSummary { pub id: String, pub name: String, pub remotes: Vec<String>,
                            pub paths: Vec<String>, pub file_count: usize, pub updated_at: DateTime<Utc> }
```

## Errors (`src/error.rs`, thiserror, user-friendly Display)

```rust
pub enum Error {
    BadPassword,                 // "wrong password"
    NoVault(PathBuf),            // "no vault at {0} — run `pablock init`"
    Exists(PathBuf),
    NotFound(String),            // "project or file not found: {0}"
    Corrupt(String),
    Invalid(String),             // validation: empty name, bad path, traversal...
    Conflict,                    // vault changed on disk since it was loaded
    Io(#[from] std::io::Error),
}
pub type Result<T> = std::result::Result<T, Error>;
```

## Vault API (`src/vault.rs`)

```rust
pub fn default_vault_path() -> PathBuf;
pub fn vault_exists(path: &Path) -> bool;

pub struct Vault { /* path, key, kdf params, disk fingerprint, pub data: Payload */ }
impl Vault {
    pub fn create(path: &Path, password: &str) -> Result<Vault>;   // Exists if file present; writes file
    pub fn open(path: &Path, password: &str) -> Result<Vault>;
    pub fn path(&self) -> &Path;
    pub fn save(&mut self) -> Result<()>;               // Err(Conflict) if file on disk changed since load/last save
    pub fn reload_if_changed(&mut self) -> Result<bool>;// re-read+decrypt with current key if disk changed; true if reloaded
                                                        // (if salt changed on disk -> Err(BadPassword); caller locks)
    pub fn change_password(&mut self, new: &str) -> Result<()>;
    pub fn settings(&self) -> &Settings;
    pub fn set_auto_lock(&mut self, minutes: u32);

    pub fn summaries(&self) -> Vec<ProjectSummary>;     // sorted updated_at desc
    pub fn project(&self, id: &str) -> Option<&Project>;
    pub fn find(&self, id_or_name: &str) -> Option<&Project>;  // id, else case-insensitive name
    pub fn create_project(&mut self, name: &str) -> Result<String>;   // returns id; Invalid if name empty
    pub fn update_project(&mut self, id: &str, patch: ProjectPatch) -> Result<()>;
    pub fn delete_project(&mut self, id: &str) -> Result<()>;
    pub fn set_file(&mut self, id: &str, path: &str, content: &str) -> Result<()>;  // validates path; old content → history if different; no-op if same
    pub fn delete_file(&mut self, id: &str, path: &str) -> Result<()>;
    pub fn rename_file(&mut self, id: &str, from: &str, to: &str) -> Result<()>;
    pub fn restore_version(&mut self, id: &str, path: &str, index: usize) -> Result<()>; // like set_file(history[index])
    pub fn find_project_for_dir(&self, dir: &Path) -> Option<String>;  // id
}
#[derive(Default)] pub struct ProjectPatch { pub name: Option<String>, pub remotes: Option<Vec<String>>,
                                             pub paths: Option<Vec<String>>, pub notes: Option<String> }
```
Mutators touch memory only and bump `updated_at`; callers call `save()`.
`validate_rel_path`: non-empty, relative, no `..` component, no leading `/` or drive, no NUL, POSIX separators.

## Project API (`src/project.rs`)

```rust
pub struct LocalFile { pub path: String, pub content: String }
pub struct Detected  { pub root: PathBuf, pub name: String, pub remote: Option<String>, pub files: Vec<LocalFile> }
pub fn find_root(dir: &Path) -> PathBuf;                 // walk up to dir containing .git (dir or file), else dir
pub fn read_git_remote(root: &Path) -> Option<String>;   // parse .git/config (origin, else first); handles `.git` file "gitdir: ..."; normalized
pub fn normalize_remote(url: &str) -> String;            // strip scheme/user/port-less, git@h:a/b→h/a/b, drop .git and trailing /, lowercase host
pub fn scan_env_files(root: &Path) -> Vec<LocalFile>;    // depth ≤ 4, skip node_modules .git dist build out .next .nuxt .turbo .venv venv vendor target coverage .cache
                                                         // match `.env`, `.env.*`, `*.env`; regular files ≤ 1 MiB, valid UTF-8
                                                         // exclude names containing .example .sample .template .dist .defaults; sorted
pub fn detect_project(dir: &Path) -> Result<Detected>;
#[derive(Clone, Copy, PartialEq, Eq, Debug)] pub enum SyncState { Synced, Modified, MissingLocal, Untracked }
pub struct FileStatus { pub path: String, pub state: SyncState }
pub fn sync_status(project: Option<&Project>, root: &Path) -> Vec<FileStatus>;   // union of vault files and scanned files, sorted
pub fn save_dir_to_vault(v: &mut Vault, dir: &Path, project_id: Option<&str>, only: Option<&[String]>) -> Result<String>;
    // resolve root; target = project_id or find_project_for_dir or new project named after root folder;
    // add remote + root path to project; set_file for each scanned (filtered) file; returns id. No save().
pub struct RestoreReport { pub written: Vec<String>, pub skipped: Vec<String>, pub unchanged: Vec<String> }
pub fn restore_to_dir(v: &mut Vault, id: &str, dir: &Path, overwrite: bool, only: Option<&[String]>) -> Result<RestoreReport>;
    // creates parent dirs; files 0600; identical → unchanged; differing existing → skipped unless overwrite;
    // refuses any path escaping dir (also after canonicalizing parents; refuses symlinked targets);
    // records dir in project.paths. No save().
```

## envparse (`src/envparse.rs`)

```rust
pub fn parse_env(text: &str) -> Vec<(String, String)>;   // ordered; dotenv semantics: # comments, `export ` prefix,
                                                         // single quotes literal, double quotes w/ \n escapes + multiline, inline # comments for unquoted
```

## CLI (clap derive)

Password: `PABLOCK_PASSWORD` env, else `--password-stdin`, else hidden prompt (rpassword).

```
pablock init                          create vault (prompt twice, min 8 chars)
pablock status [DIR]                  matched project + per-file state (● synced, ~ modified, ↓ missing-local, + untracked)
pablock save [DIR] [-p PROJECT] [--only FILE]...           alias push
pablock restore [DIR] [-p PROJECT] [-f|--force] [--only FILE]...   alias pull
pablock list                          alias ls (table: name, files, remote, updated)
pablock show PROJECT [FILE]
pablock edit PROJECT [FILE]           $VISUAL/$EDITOR (fallback nano, vi); temp in /dev/shm if present, 0600, deleted after
pablock set PROJECT FILE [--from PATH]   (stdin otherwise)
pablock rm PROJECT [FILE] [-y]
pablock rename PROJECT NEW_NAME
pablock history PROJECT FILE [--restore N]
pablock run [-p PROJECT] [--file FILE] -- CMD...           inject vars, no disk write; propagate exit code
pablock passwd
pablock where                         print vault path
pablock ui                            native desktop window
```
Colors via ANSI only when stdout is a TTY and `NO_COLOR` unset. Errors: `pablock: <msg>` to stderr, exit 1.

## GUI (src/gui, egui) — uses the Vault API directly in-process
Lock screen → project list sidebar → project detail (files, editor, masked key/value view, history, settings).
Auto-lock after `settings.auto_lock_minutes` idle; drop Vault (key zeroized). Polls `reload_if_changed` every 2s so CLI edits show up live.

## Implementation notes (core/CLI — additive, no signature changes)

- Extra public helpers: `Project::file(&self, path) -> Option<&EnvFile>`, `Project::summary()`,
  `Vault::project_mut(&mut self, id) -> Option<&mut Project>`, `Vault::unique_name(base) -> String`,
  `vault::validate_rel_path(&str) -> Result<()>`, `project::is_env_file_name`, `model::{MAX_HISTORY, MAX_PATHS}`.
  `Vault` implements `Debug` (path only, never the key).
- Project names are unique case-insensitively: `create_project` / `update_project(name)` return
  `Invalid` for a duplicate. `save_dir_to_vault` picks `name-2`, `name-3`, … when the folder name is taken.
- `update_project` normalizes + dedups `remotes`, dedups/truncates `paths` (max 5).
- `save()` when the file was deleted externally simply recreates it (no `Conflict`); `reload_if_changed`
  returns `Ok(false)` if the file is missing.
- `save_dir_to_vault(.., only)`: listed files are read directly from the root even if the scanner
  would skip them (e.g. `--only .env.example`); a missing one → `NotFound`.
- `restore_to_dir` requires `dir` to exist; it remembers the canonical `dir` in `paths` but does not bump `updated_at`.
- CLI: `history --restore N` is 1-based as printed (`#1` = newest old version); `run --file` is repeatable
  (default `.env` then `.env.local`, else the only file); `PABLOCK_NEW_PASSWORD` for non-interactive `passwd`.

## Project icons

- `Project.icon: Option<ProjectIcon { mime, data (base64), source }>` and `Project.icon_locked: bool`, both
  `serde(default)` so older vaults load unchanged. Icons live inside the encrypted payload (≤ 256 KiB each).
- `project::find_icon(root)` checks well-known favicon/logo paths (Next.js `app/icon.*`, `public/favicon.*`,
  `static/`, `assets/`, Tauri/Electron icons, repo-root `favicon.*`/`logo.*`), then one level into
  `apps/*`, `packages/*`, … preferring `web`, `www`, `site`, `app`, `frontend`, `storefront`, ….
- `save_dir_to_vault` and `restore_to_dir` call `refresh_icon` (skipped when `icon_locked`). The GUI also
  auto-detects once per session for projects whose folder exists, and lets the user choose/remove an image
  (which sets `icon_locked`).
