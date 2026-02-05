//! Tauri commands for PHP management.

use super::download::{
    download_php_internal, fetch_metadata, get_installed_patch_version, remove_php_binaries,
    remove_php_internal,
};
use super::manager::{is_version_installed, start_fpm_internal, stop_fpm_internal};
use super::model::{FpmStatus, PhpVersion};
use crate::domain::services::{caddy, reverb};
use crate::domain::settings::{model::DevMode, repository::get_dev_mode};
use crate::error::{AppError, Result};
use crate::infrastructure::{cache, db, paths};
use crate::shared::constants::settings as keys;
use crate::AppState;
use sqlx::SqlitePool;
use tauri::{AppHandle, State};

// ============================================================================
// DATABASE HELPERS
// ============================================================================

async fn set_default_version_in_db(pool: &SqlitePool, version: &str) -> Result<()> {
    sqlx::query("INSERT OR REPLACE INTO settings (key, value) VALUES (?, ?)")
        .bind(keys::PHP_DEFAULT_VERSION)
        .bind(version)
        .execute(pool)
        .await?;

    Ok(())
}

// ============================================================================
// TAURI COMMANDS
// ============================================================================

/// Lists all PHP versions with their status.
/// If `check_updates` is true, fetches metadata from server to check for updates.
#[tauri::command]
pub async fn list_php_versions(
    state: State<'_, AppState>,
    check_updates: Option<bool>,
) -> Result<Vec<PhpVersion>> {
    let default_version = db::get_default_php_version(&state.db).await?;
    let installed = db::get_installed_php_versions(&state.db).await?;
    let fpm_map = state.running_fpm.read().await;

    // Get metadata (force refresh if check_updates=true)
    let metadata = cache::get_or_fetch(
        &state.php_metadata,
        check_updates.unwrap_or(false),
        fetch_metadata,
        "PHP",
    )
    .await
    .unwrap_or_default();

    let available_versions: Vec<String> = metadata
        .iter()
        .filter(|(_, m)| !m.is_eol)
        .map(|(v, _)| v.clone())
        .collect();

    // Merge installed + available (deduplicated)
    let mut all_versions: Vec<String> = installed.clone();
    for v in &available_versions {
        if !all_versions.contains(v) {
            all_versions.push(v.clone());
        }
    }
    all_versions.sort();

    let mut versions = Vec::new();
    for v in &all_versions {
        let short = paths::version_short(v);
        let is_installed = installed.contains(v);

        let fpm_status = if !is_installed {
            FpmStatus::NotInstalled
        } else if fpm_map.contains_key(&short) {
            FpmStatus::Running
        } else {
            FpmStatus::Stopped
        };

        // Get installed and latest patch versions (only if checking updates)
        let (installed_patch, latest_patch, update_available) = if check_updates.unwrap_or(false)
            && is_installed
        {
            let installed_patch = get_installed_patch_version(v).await;
            let latest_patch = metadata.get(v.as_str()).map(|m| m.latest.clone());
            let update_available = match (&installed_patch, &latest_patch) {
                (Some(i), Some(l)) => cache::is_update_available(i, l),
                _ => false,
            };
            (installed_patch, latest_patch, update_available)
        } else {
            (None, None, false)
        };

        versions.push(PhpVersion {
            version: v.clone(),
            short: short.clone(),
            is_default: v == &default_version,
            is_installed,
            fpm_status,
            installed_patch,
            latest_patch,
            update_available,
        });
    }

    Ok(versions)
}

/// Gets the current default PHP version.
#[tauri::command]
pub async fn get_default_php_version(state: State<'_, AppState>) -> Result<String> {
    db::get_default_php_version(&state.db).await
}

/// Sets the default PHP version.
#[tauri::command]
pub async fn set_default_php_version(
    app: AppHandle,
    version: String,
    state: State<'_, AppState>,
) -> Result<()> {
    // Validate against installed versions only
    if !is_version_installed(&version) {
        return Err(AppError::PhpNotFound(format!(
            "PHP {} is not installed",
            version
        )));
    }

    set_default_version_in_db(&state.db, &version).await?;

    // Update symlinks to point to new default version (Unix only)
    paths::set_default_php_marker(&version)?;

    // Start PHP-FPM for new default version if not already running
    if !state.running_fpm.read().await.contains_key(&version) {
        start_fpm_internal(&version, state.running_fpm.clone()).await?;
    }

    // Only update Caddy configs in Native mode
    let mode = get_dev_mode(&state.db).await.unwrap_or_default();
    if mode == DevMode::Native {
        let reverb_port = reverb::repository::get_config(&state.db)
            .await
            .ok()
            .flatten()
            .map(|c| c.port);
        let garage_s3_port = crate::domain::services::garage::repository::get_config(&state.db)
            .await
            .ok()
            .flatten()
            .map(|c| c.s3_port);
        let typesense_port = crate::domain::services::typesense::repository::get_config(&state.db)
            .await
            .ok()
            .flatten()
            .map(|c| c.port);
        caddy::generate_main_caddyfile(&version, reverb_port, garage_s3_port, typesense_port)?;

        // Reconcile all project Caddyfiles (they use "default" which now resolves to new version)
        caddy::reconcile_all_projects_internal(&state.db).await?;

        // Reload Caddy to apply all changes
        caddy::reload_if_running(&state.running_caddy).await?;
    }

    // Restart Reverb if running to use new PHP version
    if state.running_reverb.read().await.is_some() {
        log::info!("[PHP] Restarting Reverb to use PHP {}", version);
        reverb::stop_reverb_internal(state.running_reverb.clone()).await;
        reverb::start_reverb_internal(
            app,
            &state.db,
            state.running_reverb.clone(),
            state.reverb_logs.clone(),
        )
        .await?;
    }

    Ok(())
}

/// Starts PHP-FPM for a specific version.
#[tauri::command]
pub async fn start_php_fpm(version: String, state: State<'_, AppState>) -> Result<()> {
    if !is_version_installed(&version) {
        return Err(AppError::PhpNotFound(format!(
            "PHP {} is not installed",
            version
        )));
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

/// Updates an installed PHP version to the latest patch.
/// Removes old binaries and downloads the latest version.
#[tauri::command]
pub async fn update_php_version(
    app: AppHandle,
    version: String,
    state: State<'_, AppState>,
) -> Result<()> {
    // Verify version exists in API metadata
    let metadata = fetch_metadata().await?;
    if !metadata.contains_key(&version) {
        return Err(AppError::PhpNotFound(version));
    }

    // Remove old binaries (keep DB entry and config)
    remove_php_binaries(&version).await?;

    // We need to unregister first to allow download_php_internal to work
    db::unregister_php_version(&state.db, &version).await?;

    // Download and re-register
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

// ============================================================================
// PHP CONFIGURATION COMMANDS
// ============================================================================

/// Gets the PHP configuration for a version.
#[tauri::command]
pub async fn get_php_config(version: String) -> Result<super::model::PhpConfig> {
    if !is_version_installed(&version) {
        return Err(AppError::PhpNotFound(format!(
            "PHP {} is not installed",
            version
        )));
    }

    super::config::parse_php_config(&version)
}

/// Updates the PHP configuration and restarts PHP-FPM if running.
#[tauri::command]
pub async fn update_php_config(
    version: String,
    config: super::model::PhpConfig,
    state: State<'_, AppState>,
) -> Result<()> {
    if !is_version_installed(&version) {
        return Err(AppError::PhpNotFound(format!(
            "PHP {} is not installed",
            version
        )));
    }

    // Validate range (1-8192 MB)
    if config.upload_max_filesize < 1 || config.upload_max_filesize > 8192 {
        return Err(AppError::InvalidInput(
            "upload_max_filesize must be between 1 and 8192 MB".to_string(),
        ));
    }
    if config.memory_limit < 1 || config.memory_limit > 8192 {
        return Err(AppError::InvalidInput(
            "memory_limit must be between 1 and 8192 MB".to_string(),
        ));
    }

    // Update the config file
    super::config::update_php_config(&version, &config)?;

    // Restart PHP-FPM if running
    let short = paths::version_short(&version);
    let is_running = {
        let fpm_map = state.running_fpm.read().await;
        fpm_map.contains_key(&short)
    };

    if is_running {
        log::info!("[PHP] Restarting PHP-FPM {} after config change", version);
        stop_fpm_internal(&version, state.running_fpm.clone()).await?;
        start_fpm_internal(&version, state.running_fpm.clone()).await?;
    }

    Ok(())
}

/// Opens the PHP config directory in the system file explorer.
#[tauri::command]
pub async fn open_php_config_dir(version: String) -> Result<()> {
    if !is_version_installed(&version) {
        return Err(AppError::PhpNotFound(format!(
            "PHP {} is not installed",
            version
        )));
    }

    let config_dir = super::config::get_config_dir_path(&version)?;

    // Create the directory if it doesn't exist
    if !config_dir.exists() {
        std::fs::create_dir_all(&config_dir).map_err(|e| {
            AppError::ConfigGeneration(format!("Failed to create config directory: {}", e))
        })?;
    }

    tauri_plugin_opener::open_path(config_dir, None::<&str>)
        .map_err(|e| AppError::ConfigGeneration(format!("Failed to open directory: {}", e)))?;

    Ok(())
}
