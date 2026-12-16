//! Tauri commands for PHP management.

use crate::AppState;
use crate::domain::services::core::versioned_runtime;
use crate::domain::services::error::ServiceError;
use crate::domain::services::php::manager::{
    is_version_installed, start_fpm_internal, stop_fpm_internal,
};
use crate::domain::services::php::model::{DISPLAY_NAME, FpmStatus, PhpVersion};
use crate::error::Result;
use crate::infra::paths;
use crate::runtime_commands;
use tauri::State;

mod mutation;
mod outcome;
mod reconciliation;
mod removal;
mod repair;

pub(crate) use removal::remove_php_version_on;
pub(crate) use repair::repair_php_default_state;
runtime_commands!(php, php, PhpVersion);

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

/// Sets the default PHP version.
#[tauri::command]
#[specta::specta]
pub async fn set_default_php_version(version: String, state: State<'_, AppState>) -> Result<()> {
    mutation::switch(&state, &version).await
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

/// Removes an installed PHP version.
#[tauri::command]
#[specta::specta]
pub async fn remove_php_version(version: String, state: State<'_, AppState>) -> Result<()> {
    remove_php_version_on(&state, version).await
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

/// Updates the PHP configuration and restarts PHP-FPM if running, then the
/// other processes on that version, which read it at their start.
#[tauri::command]
#[specta::specta]
pub async fn update_php_config(
    version: String,
    config: crate::domain::services::php::model::PhpConfig,
    state: State<'_, AppState>,
) -> Result<()> {
    require_installed(&version)?;
    state.php.service.update_config(&version, &config).await?;
    restart_on_version(&state, &version, "config change").await
}

/// Updates an installed PHP version, then starts again its PHP-FPM and the
/// other processes on that version, which keep the replaced runtime loaded
/// until their next start. On Windows the replaced files go once they have.
#[tauri::command]
#[specta::specta]
pub async fn update_php_version(version: String, state: State<'_, AppState>) -> Result<()> {
    state
        .php
        .service
        .update_version(&state.emitter, &version)
        .await?;
    let restarted = restart_on_version(&state, &version, "update").await;
    if let Err(e) =
        crate::domain::services::php::download::remove_replaced_version_trees(&version).await
    {
        log::warn!("[PHP] {e}");
    }
    restarted
}

/// Starts again every process that runs on the PHP of `version`: its
/// PHP-FPM when it runs, then the others. One that cannot start leaves the
/// others to start on the new PHP all the same, and its error is the one
/// reported.
pub(crate) async fn restart_on_version(
    state: &AppState,
    version: &str,
    reason: &str,
) -> Result<()> {
    let fpm = state
        .php
        .service
        .restart_fpm_if_running(version, reason)
        .await;
    let dependents = restart_version_dependents(state, version).await;
    fpm.map_err(Into::into).and(dependents)
}

/// Starts again what runs on the PHP of `version` besides its PHP-FPM: the
/// native Octane servers on it (ADR 0028), then Reverb when `version` is the
/// default.
async fn restart_version_dependents(state: &AppState, version: &str) -> Result<()> {
    crate::commands::services::native_octane::restart_version_native_octane(state, version).await;
    let default =
        crate::domain::services::php::repository::get_default_php_version(&state.db).await?;
    if paths::version_short(&default) != paths::version_short(version) {
        return Ok(());
    }
    // Reverb restarts under the mode lock, as the default switch does it.
    let _mode_guard = state.mode_switch_lock.lock().await;
    crate::domain::services::orchestration::restart_php_dependents(
        &state.emitter,
        &state.db,
        &state.reverb,
    )
    .await?;
    Ok(())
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
