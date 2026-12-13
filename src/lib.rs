//! pablock — encrypted, per-project vault for `.env` files.
//!
//! The core library is shared by the CLI (`src/cli.rs`) and the native GUI
//! (`src/gui/`). See `docs/CONTRACT.md` for the binding API description.

pub mod crypto;
pub mod envparse;
pub mod error;
pub mod model;
pub mod project;
pub mod vault;

pub use error::{Error, Result};
pub use model::{EnvFile, Payload, Project, ProjectIcon, ProjectSummary, Settings, Version};
pub use project::{
    Detected, FileStatus, LocalFile, RestoreReport, SyncState, detect_project, find_icon, find_root,
    load_icon_file, refresh_icon,
    normalize_remote, read_git_remote, restore_to_dir, save_dir_to_vault, scan_env_files,
    sync_status, clone_repo, clone_urls,
};
pub use vault::{ProjectPatch, Vault, default_vault_path, vault_exists};
