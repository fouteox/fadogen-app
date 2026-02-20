//! Tauri commands for PHP management.

use super::download::{download_php_internal, fetch_metadata};
use super::manager::{is_version_installed, start_fpm_internal, stop_fpm_internal};
use super::model::{FpmStatus, PhpVersion};
use super::repository as php_repo;
use std::collections::HashMap;

use crate::error::{AppError, Result};
use crate::infrastructure::{cache, paths};
use crate::AppState;
use tauri::{AppHandle, Emitter, State};

/// Validates that a PHP version is installed, returning an error if not.
fn require_installed(version: &str) -> Result<()> {
    if !is_version_installed(version) {
        return Err(AppError::PhpNotFound(format!(
            "PHP {} is not installed",
            version
        )));
    }
    Ok(())
}

/// Lists all PHP versions with their status.
#[tauri::command]
pub async fn list_php_versions(
    state: State<'_, AppState>,
    check_updates: Option<bool>,
) -> Result<Vec<PhpVersion>> {
    let check = check_updates.unwrap_or(false);

    let metadata = cache::get_or_fetch(&state.php.metadata, check, fetch_metadata, "PHP")
        .await
        .unwrap_or_else(|| {
            log::warn!("[PHP] No metadata available, listing installed versions only");
            HashMap::new()
        });

    state.php.service.list_versions(&metadata, check).await
}

/// Gets the current default PHP version.
#[tauri::command]
pub async fn get_default_php_version(state: State<'_, AppState>) -> Result<String> {
    php_repo::get_default_php_version(&state.db).await
}

/// Sets the default PHP version.
#[tauri::command]
pub async fn set_default_php_version(
    app: AppHandle,
    version: String,
    state: State<'_, AppState>,
) -> Result<()> {
    require_installed(&version)?;
    state
        .php
        .service
        .switch_default(&version, &state.caddy.running)
        .await?;

    // Restart Reverb if running (uses PHP, so needs the new default)
    if state.reverb.running.read().await.is_some() {
        log::info!("[PHP] Restarting Reverb to use PHP {}", version);
        crate::domain::services::reverb::stop_reverb_internal(state.reverb.running.clone()).await;
        crate::domain::services::reverb::start_reverb_internal(
            app,
            &state.db,
            state.reverb.running.clone(),
            state.reverb.logs.clone(),
        )
        .await?;
    }

    Ok(())
}

/// Starts PHP-FPM for a specific version.
#[tauri::command]
pub async fn start_php_fpm(version: String, state: State<'_, AppState>) -> Result<()> {
    require_installed(&version)?;
    start_fpm_internal(&version, state.php.running_fpm.clone()).await
}

/// Stops PHP-FPM for a specific version.
#[tauri::command]
pub async fn stop_php_fpm(version: String, state: State<'_, AppState>) -> Result<()> {
    stop_fpm_internal(&version, state.php.running_fpm.clone()).await
}

/// Stops all running PHP-FPM processes.
#[tauri::command]
pub async fn stop_all_php_fpm(state: State<'_, AppState>) -> Result<()> {
    super::manager::stop_all_fpm_internal(state.php.running_fpm.clone()).await;
    Ok(())
}

/// Gets the status of PHP-FPM for a specific version.
#[tauri::command]
pub async fn get_php_fpm_status(version: String, state: State<'_, AppState>) -> Result<FpmStatus> {
    let short = paths::version_short(&version);

    if !is_version_installed(&version) {
        return Ok(FpmStatus::NotInstalled);
    }
    let fpm_map = state.php.running_fpm.read().await;

    if fpm_map.contains_key(&short) {
        Ok(FpmStatus::Running)
    } else {
        Ok(FpmStatus::Stopped)
    }
}

/// Downloads and installs a PHP version.
#[tauri::command]
pub async fn download_php_version(
    app: AppHandle,
    version: String,
    state: State<'_, AppState>,
) -> Result<()> {
    download_php_internal(&app, &state.db, &version).await
}

/// Updates an installed PHP version to the latest patch.
#[tauri::command]
pub async fn update_php_version(
    app: AppHandle,
    version: String,
    state: State<'_, AppState>,
) -> Result<()> {
    state.php.service.update_version(&app, &version).await
}

/// Removes an installed PHP version.
#[tauri::command]
pub async fn remove_php_version(
    app: AppHandle,
    version: String,
    state: State<'_, AppState>,
) -> Result<()> {
    let result = state
        .php
        .service
        .remove_version(&version, &state.caddy.running)
        .await?;

    for project in result.updated_projects {
        let _ = app.emit("project-updated", &project);
    }

    Ok(())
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

/// Gets the PHP configuration for a version.
#[tauri::command]
pub async fn get_php_config(version: String) -> Result<super::model::PhpConfig> {
    require_installed(&version)?;
    super::config::parse_php_config(&version)
}

/// Updates the PHP configuration and restarts PHP-FPM if running.
#[tauri::command]
pub async fn update_php_config(
    version: String,
    config: super::model::PhpConfig,
    state: State<'_, AppState>,
) -> Result<()> {
    require_installed(&version)?;
    state.php.service.update_config(&version, &config).await
}

/// Opens the PHP config directory in the system file explorer.
#[tauri::command]
pub async fn open_php_config_dir(version: String) -> Result<()> {
    require_installed(&version)?;
    let config_dir = super::config::get_config_dir_path(&version)?;

    if !config_dir.exists() {
        std::fs::create_dir_all(&config_dir).map_err(|e| {
            AppError::ConfigGeneration(format!("Failed to create config directory: {}", e))
        })?;
    }

    tauri_plugin_opener::open_path(config_dir, None::<&str>)
        .map_err(|e| AppError::ConfigGeneration(format!("Failed to open directory: {}", e)))?;

    Ok(())
}
