//! Unified bundled runtime extraction at first launch.
//!
//! Both PHP and Node.js ship with a bundled version that needs to be
//! extracted from the app resources on first launch. This module provides
//! the [`BundledRuntime`] trait and [`ensure_bundled_extracted`] function
//! to deduplicate that pattern.

use std::path::{Path, PathBuf};

use log::{debug, info};
use sqlx::SqlitePool;

use crate::domain::services::error::Result;
use crate::infra::error::InfraError;
use crate::infra::paths;

/// Blocking extraction closure (archive_path, dest_dir) -> Result.
pub type ExtractFn = Box<dyn FnOnce(&Path, &Path) -> std::result::Result<(), InfraError> + Send>;

/// Specification for extracting a bundled runtime at first launch.
pub trait BundledRuntime: Send + Sync {
    /// Short identifier for logging (e.g., "PHP", "Node").
    fn label(&self) -> &'static str;

    /// The version string of the bundled runtime (e.g., "8.4", "22").
    fn bundled_version(&self) -> &str;

    /// Path to the binary that indicates extraction is complete.
    fn check_binary_path(&self) -> Result<PathBuf>;

    /// Resource name for the archive (e.g., "resources/php-8.4.tar.gz").
    fn archive_resource_name(&self) -> String;

    /// Produces a blocking extraction closure (archive_path, dest_dir) -> Result.
    fn make_extract_fn(&self) -> ExtractFn;

    /// Whether this launch owes the version: the first of an install, or one
    /// still installed whose files it repairs. A version the user removed, or
    /// a newer one an update of the app brings, is theirs to install.
    async fn is_wanted(&self, pool: &SqlitePool) -> Result<bool>;

    /// Register the version in DB, set default if first, run service-specific init.
    async fn register_if_needed(&self, pool: &SqlitePool) -> Result<()>;
}

/// Extracts a bundled runtime if not already done, then registers it.
pub async fn ensure_bundled_extracted<B: BundledRuntime>(b: &B, pool: &SqlitePool) -> Result<()> {
    let label = b.label();
    let version = b.bundled_version().to_string();
    let binary = b.check_binary_path()?;

    if !b.is_wanted(pool).await? {
        debug!("[{label} Extract] {label} {version} left out: another version is installed");
        return Ok(());
    }

    if !binary.exists() {
        info!("[{label} Extract] Extracting bundled {label} {version}...");

        let resource_name = b.archive_resource_name();
        let archive_path = paths::resolve_resource(&resource_name)?;
        let dest = paths::bin_dir()?;
        let extract_fn = b.make_extract_fn();

        tokio::task::spawn_blocking(move || extract_fn(&archive_path, &dest))
            .await
            .map_err(|e| InfraError::Download(format!("Task join error: {}", e)))??;

        info!("[{label} Extract] {label} {version} extracted successfully");
    } else {
        debug!(
            "[{label} Extract] {label} {version} already extracted at {}",
            binary.display()
        );
    }

    b.register_if_needed(pool).await
}
