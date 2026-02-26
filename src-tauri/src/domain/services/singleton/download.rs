//! Download and extraction utilities for singleton service binaries.

use crate::domain::services::error::Result;
use std::path::PathBuf;

/// Removes multiple directories if they exist.
pub async fn remove_dirs(dirs: &[PathBuf]) -> Result<()> {
    for dir in dirs {
        if tokio::fs::try_exists(dir).await.unwrap_or(false) {
            tokio::fs::remove_dir_all(dir).await?;
        }
    }
    Ok(())
}
