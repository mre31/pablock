//! The encrypted vault file: load, save (atomic + conflict detection), CRUD.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use chrono::Utc;
use zeroize::Zeroizing;

use crate::crypto::{self, Envelope, KdfParams, Key};
use crate::error::{Error, Result};
use crate::model::{EnvFile, MAX_HISTORY, MAX_PATHS, Payload, Project, ProjectSummary, Settings, Version};
use crate::project;

/// `$PABLOCK_VAULT` if set, else `<data dir>/pablock/vault.pablock`.
/// A legacy `vault.json` (and its `.bak`) is renamed on first use.
pub fn default_vault_path() -> PathBuf {
    if let Some(p) = std::env::var_os("PABLOCK_VAULT").filter(|p| !p.is_empty()) {
        return PathBuf::from(p);
    }
    let base = dirs::data_dir()
        .or_else(|| dirs::home_dir().map(|h| h.join(".local").join("share")))
        .unwrap_or_else(|| PathBuf::from("."));
    let dir = base.join("pablock");
    let path = dir.join("vault.pablock");
    let legacy = dir.join("vault.json");
    if !path.exists() && legacy.is_file() {
        if fs::rename(&legacy, &path).is_ok() {
            let _ = fs::rename(dir.join("vault.json.bak"), dir.join("vault.pablock.bak"));
        } else {
            return legacy;
        }
    }
    path
}

pub fn vault_exists(path: &Path) -> bool {
    path.is_file()
}

/// Partial update for [`Vault::update_project`]; `None` fields are left as is.
#[derive(Default, Clone, Debug)]
pub struct ProjectPatch {
    pub name: Option<String>,
    pub remotes: Option<Vec<String>>,
    pub paths: Option<Vec<String>>,
    pub notes: Option<String>,
}

/// An unlocked vault. The derived key is wiped from memory when dropped.
pub struct Vault {
    path: PathBuf,
    key: Key,
    kdf: KdfParams,
    /// Exact bytes of the vault file as last read or written by us.
    disk: Option<Vec<u8>>,
    pub data: Payload,
}

impl std::fmt::Debug for Vault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Vault").field("path", &self.path).finish_non_exhaustive()
    }
}

/// Validate a vault-relative file path: non-empty, relative, POSIX
/// separators, no `..`/`.`/empty components, no NUL, no drive prefix.
pub fn validate_rel_path(path: &str) -> Result<()> {
    let bad = |why: &str| Err(Error::Invalid(format!("invalid file path {path:?}: {why}")));
    if path.is_empty() {
        return bad("empty");
    }
    if path.contains('\0') {
        return bad("contains NUL");
    }
    if path.contains('\\') {
        return bad("use `/` as separator");
    }
    if path.starts_with('/') {
        return bad("must be relative");
    }
    let b = path.as_bytes();
    if b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic() {
        return bad("must be relative");
    }
    for comp in path.split('/') {
        match comp {
            "" => return bad("empty path component"),
            "." | ".." => return bad("`.` and `..` are not allowed"),
            _ => {}
        }
    }
    Ok(())
}

fn read_disk(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn decrypt_payload(key: &Key, env: &Envelope) -> Result<Payload> {
    let pt = crypto::open(key, env)?;
    serde_json::from_slice(&pt).map_err(|e| Error::Corrupt(format!("bad payload: {e}")))
}

/// Write `bytes` to `path` with mode 0600, fsync it.
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        f.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    f.write_all(bytes)?;
    f.sync_all()
}

fn ensure_dir(dir: &Path) -> std::io::Result<()> {
    if dir.as_os_str().is_empty() || dir.is_dir() {
        return Ok(());
    }
    let mut b = fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        b.mode(0o700);
    }
    b.create(dir)
}

fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

impl Vault {
    /// Create a new empty vault file. Fails with [`Error::Exists`] if present.
    pub fn create(path: &Path, password: &str) -> Result<Vault> {
        if path.exists() {
            return Err(Error::Exists(path.to_path_buf()));
        }
        let kdf = KdfParams::generate();
        let key = kdf.derive(password)?;
        let mut v = Vault { path: path.to_path_buf(), key, kdf, disk: None, data: Payload::default() };
        v.save()?;
        Ok(v)
    }

    /// Open and decrypt an existing vault.
    pub fn open(path: &Path, password: &str) -> Result<Vault> {
        let bytes = read_disk(path)?.ok_or_else(|| Error::NoVault(path.to_path_buf()))?;
        let env = Envelope::parse(&bytes)?;
        let key = env.kdf.derive(password)?;
        let data = decrypt_payload(&key, &env)?;
        Ok(Vault { path: path.to_path_buf(), key, kdf: env.kdf, disk: Some(bytes), data })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Encrypt and atomically write the vault. Returns [`Error::Conflict`] if
    /// the file on disk changed since it was loaded / last saved by us.
    pub fn save(&mut self) -> Result<()> {
        let current = read_disk(&self.path)?;
        if let Some(cur) = &current
            && self.disk.as_deref() != Some(cur.as_slice())
        {
            return Err(Error::Conflict);
        }
        let plain = Zeroizing::new(
            serde_json::to_vec(&self.data).map_err(|e| Error::Corrupt(format!("serialize: {e}")))?,
        );
        let bytes = crypto::seal(&self.key, &self.kdf, &plain)?.to_bytes();

        let dir = self.path.parent().unwrap_or(Path::new(""));
        ensure_dir(dir)?;
        if let Some(cur) = &current {
            write_private(&sibling(&self.path, ".bak"), cur)?;
        }
        let tmp = sibling(&self.path, ".tmp");
        if let Err(e) = write_private(&tmp, &bytes).and_then(|_| fs::rename(&tmp, &self.path)) {
            let _ = fs::remove_file(&tmp);
            return Err(e.into());
        }
        #[cfg(unix)]
        {
            let d = if dir.as_os_str().is_empty() { Path::new(".") } else { dir };
            if let Ok(f) = fs::File::open(d) {
                let _ = f.sync_all();
            }
        }
        self.disk = Some(bytes);
        Ok(())
    }

    /// Re-read and decrypt the vault if another process changed it.
    /// Returns `Ok(true)` if the in-memory data was replaced. If the key
    /// parameters changed on disk (password changed elsewhere) this returns
    /// [`Error::BadPassword`]; the caller should lock.
    pub fn reload_if_changed(&mut self) -> Result<bool> {
        let Some(bytes) = read_disk(&self.path)? else {
            return Ok(false);
        };
        if self.disk.as_deref() == Some(bytes.as_slice()) {
            return Ok(false);
        }
        let env = Envelope::parse(&bytes)?;
        if env.kdf != self.kdf {
            return Err(Error::BadPassword);
        }
        self.data = decrypt_payload(&self.key, &env)?;
        self.disk = Some(bytes);
        Ok(true)
    }

    /// Re-key with a new password (new salt) and save.
    pub fn change_password(&mut self, new: &str) -> Result<()> {
        let kdf = KdfParams::generate();
        let key = kdf.derive(new)?;
        let old_kdf = std::mem::replace(&mut self.kdf, kdf);
        let old_key = std::mem::replace(&mut self.key, key);
        if let Err(e) = self.save() {
            self.kdf = old_kdf;
            self.key = old_key;
            return Err(e);
        }
        Ok(())
    }

    pub fn settings(&self) -> &Settings {
        &self.data.settings
    }

    pub fn set_auto_lock(&mut self, minutes: u32) {
        self.data.settings.auto_lock_minutes = minutes;
    }

    // ---- queries ---------------------------------------------------------

    /// All projects, most recently updated first.
    pub fn summaries(&self) -> Vec<ProjectSummary> {
        let mut v: Vec<_> = self.data.projects.iter().map(Project::summary).collect();
        v.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then_with(|| a.name.cmp(&b.name)));
        v
    }

    pub fn project(&self, id: &str) -> Option<&Project> {
        self.data.projects.iter().find(|p| p.id == id)
    }

    /// Mutable access by id (core-internal helper, also handy for UIs).
    pub fn project_mut(&mut self, id: &str) -> Option<&mut Project> {
        self.data.projects.iter_mut().find(|p| p.id == id)
    }

    /// Look up by id, else by case-insensitive name.
    pub fn find(&self, id_or_name: &str) -> Option<&Project> {
        self.project(id_or_name).or_else(|| {
            let lower = id_or_name.trim().to_lowercase();
            self.data.projects.iter().find(|p| p.name.to_lowercase() == lower)
        })
    }

    fn name_taken(&self, name: &str, except_id: Option<&str>) -> bool {
        let lower = name.to_lowercase();
        self.data
            .projects
            .iter()
            .any(|p| Some(p.id.as_str()) != except_id && p.name.to_lowercase() == lower)
    }

    /// A project name not yet used: `base`, `base-2`, `base-3`, …
    pub fn unique_name(&self, base: &str) -> String {
        let base = if base.trim().is_empty() { "project" } else { base.trim() };
        if !self.name_taken(base, None) {
            return base.to_string();
        }
        (2..).map(|n| format!("{base}-{n}")).find(|n| !self.name_taken(n, None)).unwrap()
    }

    fn project_mut_or(&mut self, id: &str) -> Result<&mut Project> {
        self.project_mut(id).ok_or_else(|| Error::NotFound(id.to_string()))
    }

    // ---- mutators (memory only; call save()) -------------------------------

    pub fn create_project(&mut self, name: &str) -> Result<String> {
        let name = name.trim();
        if name.is_empty() {
            return Err(Error::Invalid("project name must not be empty".into()));
        }
        if self.name_taken(name, None) {
            return Err(Error::Invalid(format!("a project named {name:?} already exists")));
        }
        let now = Utc::now();
        let id = uuid::Uuid::new_v4().to_string();
        self.data.projects.push(Project {
            id: id.clone(),
            name: name.to_string(),
            remotes: Vec::new(),
            paths: Vec::new(),
            notes: String::new(),
            created_at: now,
            updated_at: now,
            files: Vec::new(),
            icon: None,
            icon_locked: false,
        });
        Ok(id)
    }

    pub fn update_project(&mut self, id: &str, patch: ProjectPatch) -> Result<()> {
        if let Some(name) = &patch.name {
            let name = name.trim();
            if name.is_empty() {
                return Err(Error::Invalid("project name must not be empty".into()));
            }
            if self.name_taken(name, Some(id)) {
                return Err(Error::Invalid(format!("a project named {name:?} already exists")));
            }
        }
        let p = self.project_mut_or(id)?;
        if let Some(name) = patch.name {
            p.name = name.trim().to_string();
        }
        if let Some(remotes) = patch.remotes {
            let mut out: Vec<String> = Vec::new();
            for r in remotes.iter().map(|r| project::normalize_remote(r)).filter(|r| !r.is_empty()) {
                if !out.contains(&r) {
                    out.push(r);
                }
            }
            p.remotes = out;
        }
        if let Some(paths) = patch.paths {
            let mut out: Vec<String> = Vec::new();
            for s in paths.into_iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
                if !out.contains(&s) {
                    out.push(s);
                }
            }
            out.truncate(MAX_PATHS);
            p.paths = out;
        }
        if let Some(notes) = patch.notes {
            p.notes = notes;
        }
        p.updated_at = Utc::now();
        Ok(())
    }

    pub fn delete_project(&mut self, id: &str) -> Result<()> {
        let before = self.data.projects.len();
        self.data.projects.retain(|p| p.id != id);
        if self.data.projects.len() == before {
            return Err(Error::NotFound(id.to_string()));
        }
        Ok(())
    }

    /// Create or update a file. Old content goes to history (newest first,
    /// max 20). Writing identical content is a no-op.
    pub fn set_file(&mut self, id: &str, path: &str, content: &str) -> Result<()> {
        validate_rel_path(path)?;
        let p = self.project_mut_or(id)?;
        let now = Utc::now();
        match p.files.iter_mut().find(|f| f.path == path) {
            Some(f) if f.content == content => return Ok(()),
            Some(f) => {
                let old = std::mem::replace(&mut f.content, content.to_string());
                f.history.insert(0, Version { content: old, saved_at: f.updated_at });
                f.history.truncate(MAX_HISTORY);
                f.updated_at = now;
            }
            None => {
                p.files.push(EnvFile {
                    path: path.to_string(),
                    content: content.to_string(),
                    updated_at: now,
                    history: Vec::new(),
                });
                p.files.sort_by(|a, b| a.path.cmp(&b.path));
            }
        }
        p.updated_at = now;
        Ok(())
    }

    pub fn delete_file(&mut self, id: &str, path: &str) -> Result<()> {
        let p = self.project_mut_or(id)?;
        let before = p.files.len();
        p.files.retain(|f| f.path != path);
        if p.files.len() == before {
            return Err(Error::NotFound(path.to_string()));
        }
        p.updated_at = Utc::now();
        Ok(())
    }

    pub fn rename_file(&mut self, id: &str, from: &str, to: &str) -> Result<()> {
        validate_rel_path(to)?;
        let p = self.project_mut_or(id)?;
        if from == to {
            return if p.file(from).is_some() { Ok(()) } else { Err(Error::NotFound(from.to_string())) };
        }
        if p.file(to).is_some() {
            return Err(Error::Invalid(format!("file {to:?} already exists")));
        }
        let f = p.files.iter_mut().find(|f| f.path == from).ok_or_else(|| Error::NotFound(from.to_string()))?;
        f.path = to.to_string();
        p.files.sort_by(|a, b| a.path.cmp(&b.path));
        p.updated_at = Utc::now();
        Ok(())
    }

    /// Make history entry `index` (0 = newest) the current content.
    pub fn restore_version(&mut self, id: &str, path: &str, index: usize) -> Result<()> {
        let p = self.project(id).ok_or_else(|| Error::NotFound(id.to_string()))?;
        let f = p.file(path).ok_or_else(|| Error::NotFound(path.to_string()))?;
        let content = f
            .history
            .get(index)
            .ok_or_else(|| Error::NotFound(format!("{path} version #{index}")))?
            .content
            .clone();
        self.set_file(id, path, &content)
    }

    /// Which project does `dir` belong to? Matches by git remote first, then
    /// by a remembered local path of the repo root.
    pub fn find_project_for_dir(&self, dir: &Path) -> Option<String> {
        let root = project::find_root(dir);
        if let Some(remote) = project::read_git_remote(&root)
            && let Some(p) = self.data.projects.iter().find(|p| p.remotes.contains(&remote))
        {
            return Some(p.id.clone());
        }
        let root_s = root.to_string_lossy();
        self.data
            .projects
            .iter()
            .find(|p| p.paths.iter().any(|s| s.as_str() == root_s))
            .map(|p| p.id.clone())
    }
}
