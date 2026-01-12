//! Tauri commands for PHP management.

use super::download::{download_php_internal, fetch_metadata, remove_php_internal};
use super::manager::{is_version_installed, start_fpm_internal, stop_fpm_internal};
use super::model::{FpmStatus, PhpVersion, ALL_VERSIONS};
use crate::error::{AppError, Result};
use crate::infrastructure::{db, paths};
use crate::AppState;
use sqlx::SqlitePool;
use tauri::{AppHandle, State};

// ============================================================================
// DATABASE HELPERS
// ============================================================================

async fn set_default_version_in_db(pool: &SqlitePool, version: &str) -> Result<()> {
    sqlx::query("INSERT OR REPLACE INTO settings (key, value) VALUES ('php_default_version', ?)")
        .bind(version)
        .execute(pool)
        .await?;

    Ok(())
}

// ============================================================================
// TAURI COMMANDS
// ============================================================================

/// Lists all PHP versions with their status.
#[tauri::command]
pub async fn list_php_versions(state: State<'_, AppState>) -> Result<Vec<PhpVersion>> {
    let default_version = db::get_default_php_version(&state.db).await?;
    let installed = db::get_installed_php_versions(&state.db).await?;
    let fpm_map = state.running_fpm.read().await;

    let versions = ALL_VERSIONS
        .iter()
        .map(|&v| {
            let short = paths::version_short(v);
            let is_installed = installed.contains(&v.to_string());

            let fpm_status = if !is_installed {
                FpmStatus::NotInstalled
            } else if fpm_map.contains_key(&short) {
                FpmStatus::Running
            } else {
                FpmStatus::Stopped
            };

            PhpVersion {
                version: v.to_string(),
                short: short.clone(),
                is_default: v == default_version,
                is_installed,
                fpm_status,
            }
        })
        .collect();

    Ok(versions)
}

/// Gets the current default PHP version.
#[tauri::command]
pub async fn get_default_php_version(state: State<'_, AppState>) -> Result<String> {
    db::get_default_php_version(&state.db).await
}

/// Sets the default PHP version.
#[tauri::command]
pub async fn set_default_php_version(version: String, state: State<'_, AppState>) -> Result<()> {
    if !ALL_VERSIONS.contains(&version.as_str()) {
        return Err(AppError::PhpNotFound(version));
    }

    // Check if version is installed
    if !is_version_installed(&version) {
        return Err(AppError::PhpNotFound(format!(
            "PHP {} is not installed",
            version
        )));
    }

    set_default_version_in_db(&state.db, &version).await
}

/// Starts PHP-FPM for a specific version.
#[tauri::command]
pub async fn start_php_fpm(version: String, state: State<'_, AppState>) -> Result<()> {
    if !ALL_VERSIONS.contains(&version.as_str()) {
        return Err(AppError::PhpNotFound(version));
    }

    start_fpm_internal(&version, state.running_fpm.clone()).await
}

/// Stops PHP-FPM for a specific version.
#[tauri::command]
pub async fn stop_php_fpm(version: String, state: State<'_, AppState>) -> Result<()> {
    stop_fpm_internal(&version, state.running_fpm.clone()).await
}

/// Stops all running PHP-FPM processes.
#[tauri::command]
pub async fn stop_all_php_fpm(state: State<'_, AppState>) -> Result<()> {
    super::manager::stop_all_fpm_internal(state.running_fpm.clone()).await;
    Ok(())
}

/// Gets the status of PHP-FPM for a specific version.
#[tauri::command]
pub async fn get_php_fpm_status(version: String, state: State<'_, AppState>) -> Result<FpmStatus> {
    let short = paths::version_short(&version);

    if !is_version_installed(&version) {
        return Ok(FpmStatus::NotInstalled);
    }

    let fpm_map = state.running_fpm.read().await;

    if fpm_map.contains_key(&short) {
        Ok(FpmStatus::Running)
    } else {
        Ok(FpmStatus::Stopped)
    }
}

// ============================================================================
// PHP DOWNLOAD COMMANDS
// ============================================================================

/// Downloads and installs a PHP version.
#[tauri::command]
pub async fn download_php_version(
    app: AppHandle,
    version: String,
    state: State<'_, AppState>,
) -> Result<()> {
    download_php_internal(&app, &state.db, &version).await
}

/// Removes an installed PHP version.
#[tauri::command]
pub async fn remove_php_version(version: String, state: State<'_, AppState>) -> Result<()> {
    remove_php_internal(&state.db, &version).await
}

/// Gets available PHP versions from the server.
#[tauri::command]
pub async fn get_available_php_versions() -> Result<Vec<String>> {
    let metadata = fetch_metadata().await?;
    let versions: Vec<String> = metadata
        .into_iter()
        .filter(|(_, meta)| !meta.is_eol)
        .map(|(version, _)| version)
        .collect();
    Ok(versions)
}
