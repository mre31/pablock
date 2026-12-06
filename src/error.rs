use std::path::PathBuf;

/// Every failure the core library can report. `Display` messages are meant to
/// be shown to end users as-is.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("wrong password")]
    BadPassword,
    #[error("no vault at {} — run `pablock init`", .0.display())]
    NoVault(PathBuf),
    #[error("already exists: {}", .0.display())]
    Exists(PathBuf),
    #[error("project or file not found: {0}")]
    NotFound(String),
    #[error("vault file is corrupt: {0}")]
    Corrupt(String),
    #[error("{0}")]
    Invalid(String),
    #[error("the vault was changed by another pablock process — reload and try again")]
    Conflict,
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, Error>;
