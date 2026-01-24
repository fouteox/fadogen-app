//! Composer extraction module.
//!
//! Handles extraction of bundled composer.phar at first launch.

use crate::error::{AppError, Result};
use crate::infrastructure::{db, paths};
use log::{debug, info};
use sqlx::SqlitePool;
use std::path::Path;
use tauri::{AppHandle, Manager};

/// Extracts bundled composer.phar at first launch.
pub async fn ensure_bundled_composer_extracted(app: &AppHandle, pool: &SqlitePool) -> Result<()> {
    let phar_path = paths::composer_phar_path()?;

    // Skip if already extracted
    if phar_path.exists() {
        debug!(
            "[Composer Extract] Already available at {}",
            phar_path.display()
        );

        // Ensure registered in DB (extract version if needed)
        if db::get_installed_composer_version(pool).await?.is_none() {
            if let Some(version) = extract_version_from_phar(&phar_path).await {
                db::set_composer_version(pool, &version).await?;
            }
        }
        return Ok(());
    }

    info!("[Composer Extract] Extracting bundled Composer...");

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
            debug!("[Composer Extract] Using dev path: {}", dev_path.display());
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
    let binaries_dir = paths::binaries_dir()?;
    tokio::fs::create_dir_all(&binaries_dir).await?;

    // Copy to binaries dir
    tokio::fs::copy(&source_path, &phar_path).await?;

    // Extract and register version
    if let Some(version) = extract_version_from_phar(&phar_path).await {
        db::set_composer_version(pool, &version).await?;
        info!(
            "[Composer Extract] Composer {} extracted successfully",
            version
        );
    } else {
        // Register with unknown version if extraction fails
        db::set_composer_version(pool, "unknown").await?;
        info!("[Composer Extract] Composer extracted (version unknown)");
    }

    Ok(())
}

/// Extracts version from composer.phar using PHP.
/// Returns None if PHP is not available or version extraction fails.
async fn extract_version_from_phar(phar_path: &Path) -> Option<String> {
    // Get PHP CLI path (use default version 8.4)
    let php_cli = paths::php_binary_path("8.4", "cli").ok()?;

    if !php_cli.exists() {
        debug!("[Composer Extract] PHP CLI not found, skipping version extraction");
        return None;
    }

    let phar = phar_path.to_path_buf();
    let php = php_cli.clone();

    // Use spawn_blocking since std::process::Command is blocking
    let result = tokio::task::spawn_blocking(move || {
        let output = std::process::Command::new(&php)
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
        let first_line = stdout.lines().next()?;

        first_line
            .strip_prefix("Composer version ")?
            .split_whitespace()
            .next()
            .map(|s| s.to_string())
    })
    .await
    .ok()?;

    result
}
