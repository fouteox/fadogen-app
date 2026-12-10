//! Infrastructure error types.
//!
//! `InfraError` captures all technical/infrastructure failures (IO, database,
//! keyring, downloads, path resolution). Domain errors embed it via `#[from]`
//! so that `?` propagation works transparently.

use thiserror::Error;

#[derive(Debug, Error)]
pub enum InfraError {
    #[error("Database error: {0}")]
    Database(#[from] sqlx::Error),

    #[error("Database migration failed: {0}")]
    Migration(#[from] sqlx::migrate::MigrateError),

    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Path error: {0}")]
    Path(String),

    #[error("Download error: {0}")]
    Download(String),

    /// The server answered 404. Distinct from every other download failure:
    /// a metadata file this platform does not have answers 404, while an
    /// offline machine answers nothing, and the two mean opposite things
    /// (ADR 0025).
    #[error("Not found: {0}")]
    NotFound(String),

    /// A program outside the app holds the path: Windows refuses to rename
    /// or delete it until that program lets it go.
    #[error("A program outside Fadogen holds {0}")]
    InUse(String),

    #[error("Keyring error: {0}")]
    Keyring(String),

    #[error("SSH error: {0}")]
    Ssh(String),
}

impl From<keyring_core::Error> for InfraError {
    fn from(e: keyring_core::Error) -> Self {
        InfraError::Keyring(e.to_string())
    }
}

impl From<crate::shared::shell::NulInValue> for InfraError {
    fn from(e: crate::shared::shell::NulInValue) -> Self {
        InfraError::Ssh(e.to_string())
    }
}

pub type Result<T> = std::result::Result<T, InfraError>;
