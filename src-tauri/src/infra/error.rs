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

pub type Result<T> = std::result::Result<T, InfraError>;
