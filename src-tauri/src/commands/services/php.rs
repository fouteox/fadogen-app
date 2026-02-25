//! Tauri commands for PHP management.

use crate::domain::services::php::download::fetch_metadata;
use crate::domain::services::php::manager::{
    is_version_installed, start_fpm_internal, stop_fpm_internal,
};
use crate::domain::services::php::model::{DISPLAY_NAME, FpmStatus, PhpVersion};
use crate::domain::services::php::repository as php_repo;

use crate::AppState;
use crate::domain::services::error::ServiceError;
use crate::error::Result;
use crate::infra::download::DownloadProgress;
use crate::infra::paths;
use crate::progress_fn;
use crate::shared::constants::events;
use crate::shared::events as typed_events;
use tauri::State;

/// Validates that a PHP version is installed, returning an error if not.
fn require_installed(version: &str) -> Result<()> {
    if !is_version_installed(version) {
        return Err(ServiceError::VersionNotFound {
            service: DISPLAY_NAME,
            version: version.to_string(),
        }
        .into());
    }
    Ok(())
}

/// Lists all PHP versions with their status.
#[tauri::command]
#[specta::specta]
pub async fn list_php_versions(
    state: State<'_, AppState>,
    check_updates: Option<bool>,
) -> Result<Vec<PhpVersion>> {
    Ok(state
        .php
        .service
        .list_versions(check_updates.unwrap_or(false))
        .await?)
}

/// Gets the current default PHP version.
#[tauri::command]
#[specta::specta]
pub async fn get_default_php_version(state: State<'_, AppState>) -> Result<String> {
    Ok(php_repo::get_default_php_version(&state.db).await?)
}

/// Sets the default PHP version.
#[tauri::command]
#[specta::specta]
pub async fn set_default_php_version(version: String, state: State<'_, AppState>) -> Result<()> {
    require_installed(&version)?;
    state
        .php
        .service
        .switch_default(&version, &state.caddy.running)
        .await?;

    crate::commands::lifecycle::restart_php_dependents(&state.emitter, &state.db, &state.reverb)
        .await?;

    Ok(())
}

/// Starts PHP-FPM for a specific version.
#[tauri::command]
#[specta::specta]
pub async fn start_php_fpm(version: String, state: State<'_, AppState>) -> Result<()> {
    require_installed(&version)?;
    Ok(start_fpm_internal(&version, state.php.running_fpm.clone()).await?)
}

/// Stops PHP-FPM for a specific version.
#[tauri::command]
#[specta::specta]
pub async fn stop_php_fpm(version: String, state: State<'_, AppState>) -> Result<()> {
    Ok(stop_fpm_internal(&version, state.php.running_fpm.clone()).await?)
}

/// Stops all running PHP-FPM processes.
#[tauri::command]
#[specta::specta]
pub async fn stop_all_php_fpm(state: State<'_, AppState>) -> Result<()> {
    crate::domain::services::php::manager::stop_all_fpm_internal(state.php.running_fpm.clone())
        .await;
    Ok(())
}

/// Gets the status of PHP-FPM for a specific version.
#[tauri::command]
#[specta::specta]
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
#[specta::specta]
pub async fn download_php_version(
    version: String,
    on_progress: tauri::ipc::Channel<DownloadProgress>,
    state: State<'_, AppState>,
) -> Result<()> {
    Ok(state
        .php
        .service
        .download_version(&state.emitter, progress_fn!(on_progress), &version)
        .await?)
}

/// Updates an installed PHP version to the latest patch.
#[tauri::command]
#[specta::specta]
pub async fn update_php_version(
    version: String,
    on_progress: tauri::ipc::Channel<DownloadProgress>,
    state: State<'_, AppState>,
) -> Result<()> {
    Ok(state
        .php
        .service
        .update_version(&state.emitter, progress_fn!(on_progress), &version)
        .await?)
}

/// Removes an installed PHP version.
#[tauri::command]
#[specta::specta]
pub async fn remove_php_version(version: String, state: State<'_, AppState>) -> Result<()> {
    let result = state
        .php
        .service
        .remove_version(&version, &state.caddy.running)
        .await?;

    for project in result.updated_projects {
        state.emitter.emit_serialized(
            events::PROJECT_UPDATED,
            &typed_events::ProjectUpdated { project },
        );
    }

    Ok(())
}

/// Gets available PHP versions from the server.
#[tauri::command]
#[specta::specta]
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
#[specta::specta]
pub async fn get_php_config(
    version: String,
) -> Result<crate::domain::services::php::model::PhpConfig> {
    require_installed(&version)?;
    Ok(crate::domain::services::php::config::parse_php_config(
        &version,
    )?)
}

/// Updates the PHP configuration and restarts PHP-FPM if running.
#[tauri::command]
#[specta::specta]
pub async fn update_php_config(
    version: String,
    config: crate::domain::services::php::model::PhpConfig,
    state: State<'_, AppState>,
) -> Result<()> {
    require_installed(&version)?;
    Ok(state.php.service.update_config(&version, &config).await?)
}

/// Opens the PHP config directory in the system file explorer.
#[tauri::command]
#[specta::specta]
pub async fn open_php_config_dir(version: String) -> Result<()> {
    require_installed(&version)?;
    let config_dir = crate::domain::services::php::config::get_config_dir_path(&version)?;

    if !config_dir.exists() {
        std::fs::create_dir_all(&config_dir).map_err(|e| {
            ServiceError::ConfigGeneration(format!("Failed to create config directory: {}", e))
        })?;
    }

    tauri_plugin_opener::open_path(config_dir, None::<&str>)
        .map_err(|e| ServiceError::ConfigGeneration(format!("Failed to open directory: {}", e)))?;

    Ok(())
}
