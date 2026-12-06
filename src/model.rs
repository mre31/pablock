//! Plain serde data types stored (encrypted) inside the vault.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Maximum number of old versions kept per file.
pub const MAX_HISTORY: usize = 20;
/// Maximum number of remembered local paths per project.
pub const MAX_PATHS: usize = 5;

/// The decrypted vault contents.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Payload {
    pub projects: Vec<Project>,
    #[serde(default)]
    pub settings: Settings,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Settings {
    /// Lock the GUI after this many idle minutes (0 = never).
    #[serde(default = "default_auto_lock")]
    pub auto_lock_minutes: u32,
}

fn default_auto_lock() -> u32 {
    10
}

impl Default for Settings {
    fn default() -> Self {
        Settings { auto_lock_minutes: default_auto_lock() }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Project {
    /// uuid v4
    pub id: String,
    pub name: String,
    /// Normalized remotes, e.g. `github.com/acme/web`.
    pub remotes: Vec<String>,
    /// Absolute directories, most recent first, max 5, deduplicated.
    pub paths: Vec<String>,
    #[serde(default)]
    pub notes: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// Sorted by path.
    pub files: Vec<EnvFile>,
    /// Project icon (favicon/logo found in the repo, or a user-chosen image).
    /// Stored inside the encrypted payload so it survives deleting the repo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<ProjectIcon>,
    /// When true the icon was set/removed by hand and auto-detection leaves it alone.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub icon_locked: bool,
}

/// An image file stored in the vault (≤ `MAX_ICON_BYTES`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ProjectIcon {
    /// `image/png`, `image/svg+xml`, `image/x-icon`, `image/jpeg`, `image/webp`, `image/gif`, `image/bmp`
    pub mime: String,
    /// Standard base64 of the file bytes.
    pub data: String,
    /// Relative path inside the project it was found at, or `custom`.
    pub source: String,
}

/// Largest icon file pablock will store.
pub const MAX_ICON_BYTES: u64 = 256 * 1024;

impl Project {
    pub fn file(&self, path: &str) -> Option<&EnvFile> {
        self.files.iter().find(|f| f.path == path)
    }

    pub fn summary(&self) -> ProjectSummary {
        ProjectSummary {
            id: self.id.clone(),
            name: self.name.clone(),
            remotes: self.remotes.clone(),
            paths: self.paths.clone(),
            file_count: self.files.len(),
            updated_at: self.updated_at,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct EnvFile {
    /// Relative POSIX path: `.env`, `apps/web/.env.local`.
    pub path: String,
    pub content: String,
    pub updated_at: DateTime<Utc>,
    /// Newest first, max 20.
    #[serde(default)]
    pub history: Vec<Version>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Version {
    pub content: String,
    pub saved_at: DateTime<Utc>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ProjectSummary {
    pub id: String,
    pub name: String,
    pub remotes: Vec<String>,
    pub paths: Vec<String>,
    pub file_count: usize,
    pub updated_at: DateTime<Utc>,
}
