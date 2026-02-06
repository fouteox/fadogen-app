//! Composer extraction module.
//!
//! Handles extraction of bundled composer.phar at first launch.

use crate::error::{AppError, Result};
use super::repository as composer_repo;
use crate::domain::services::php::repository as php_repo;
use crate::infrastructure::paths;
use log::info;
use sqlx::SqlitePool;
use std::path::Path;
use tauri::{AppHandle, Manager};

/// Extracts bundled composer.phar at first launch.
pub async fn ensure_bundled_composer_extracted(app: &AppHandle, pool: &SqlitePool) -> Result<()> {
    let phar_path = paths::composer_phar_path()?;
    let default_php = php_repo::get_default_php_version(pool).await?;

    // Skip if already extracted
    if phar_path.exists() {
        // Ensure registered in DB (extract version if needed)
        if composer_repo::get_installed_composer_version(pool).await?.is_none() {
            if let Some(version) = extract_version_from_phar(&phar_path, &default_php).await {
                composer_repo::set_composer_version(pool, &version).await?;
            }
        }
        return Ok(());
    }

    info!("[Composer] Extracting bundled Composer...");

    // Get from resources
    let resource_dir = app
        .path()
        .resource_dir()
        .map_err(|e| AppError::Path(format!("Could not get resource dir: {}", e)))?;
    let mut source_path = resource_dir.join("composer.phar");

    // Fallback for dev mode
    if !source_path.exists() {
        let dev_path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("resources")
            .join("composer.phar");
        if dev_path.exists() {
            source_path = dev_path;
        }
    }

    if !source_path.exists() {
        return Err(AppError::Path(format!(
            "Bundled Composer not found at {}",
            source_path.display()
        )));
    }

    // Ensure binaries directory exists
    let bin_dir = paths::bin_dir()?;
    tokio::fs::create_dir_all(&bin_dir).await?;

    // Copy to binaries dir
    tokio::fs::copy(&source_path, &phar_path).await?;

    // Extract and register version
    if let Some(version) = extract_version_from_phar(&phar_path, &default_php).await {
        composer_repo::set_composer_version(pool, &version).await?;
        info!("[Composer] Composer {} extracted successfully", version);
    } else {
        // Register with unknown version if extraction fails
        composer_repo::set_composer_version(pool, "unknown").await?;
        info!("[Composer] Composer extracted (version unknown)");
    }

    Ok(())
}

/// Extracts version from composer.phar using PHP.
/// Returns None if PHP is not available or version extraction fails.
async fn extract_version_from_phar(phar_path: &Path, php_version: &str) -> Option<String> {
    let php_cli = paths::php_binary_path(php_version, "cli").ok()?;

    if !php_cli.exists() {
        return None;
    }

    let phar = phar_path.to_path_buf();
    let version = php_version.to_string();

    tokio::task::spawn_blocking(move || {
        let output = paths::php_command(&version)
            .ok()?
            .arg(&phar)
            .arg("--version")
            .arg("--no-ansi")
            .output()
            .ok()?;

        if !output.status.success() {
            return None;
        }

        // Parse "Composer version 2.8.12 ..."
        let stdout = String::from_utf8_lossy(&output.stdout);
        let first_line = stdout.lines().next()?.trim();

        first_line
            .strip_prefix("Composer version ")?
            .split_whitespace()
            .next()
            .map(|s| s.to_string())
    })
    .await
    .ok()?
}
