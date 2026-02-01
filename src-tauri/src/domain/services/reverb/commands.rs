//! Tauri commands for Reverb management.

use super::model::{ReverbConfig, ReverbStatus, ReverbStatusResponse, REVERB_DEFAULT_PORT};
use super::{download, manager, repository};
use crate::domain::services::caddy;
use crate::domain::settings::repository::get_dev_mode;
use crate::domain::settings::DevMode;
use crate::error::{AppError, Result};
use crate::AppState;
use log::info;
use sqlx::SqlitePool;
use tauri::State;

/// Gets the Garage S3 port if installed.
async fn get_garage_s3_port(pool: &SqlitePool) -> Option<u16> {
    crate::domain::services::garage::repository::get_config(pool)
        .await
        .ok()
        .flatten()
        .map(|c| c.s3_port)
}

/// Regenerates the main Caddyfile with current Reverb and Garage ports.
async fn regenerate_caddyfile(pool: &SqlitePool, reverb_port: Option<u16>) {
    let Ok(default_php) = crate::infrastructure::db::get_default_php_version(pool).await else {
        log::warn!("[Reverb] Failed to get default PHP version");
        return;
    };

    let garage_s3_port = get_garage_s3_port(pool).await;

    if let Err(e) = caddy::generate_main_caddyfile(&default_php, reverb_port, garage_s3_port) {
        log::warn!("[Reverb] Failed to regenerate Caddyfile: {}", e);
    }
}

/// Gets the current Reverb status.
#[tauri::command]
pub async fn get_reverb_status(state: State<'_, AppState>) -> Result<ReverbStatusResponse> {
    let pool = &state.db;
    let running = state.running_reverb.read().await;
    let startup_error = state.reverb_startup_error.read().await;
    let metadata = state.reverb_metadata.read().await;

    let config = repository::get_config(pool).await?;

    let status = match (&config, running.is_some()) {
        (None, _) => ReverbStatus::NotInstalled,
        (Some(_), true) => ReverbStatus::Running,
        (Some(_), false) => ReverbStatus::Stopped,
    };

    let (latest_version, update_available) = match (&config, &*metadata) {
        (Some(cfg), Some(meta)) => {
            let update = cfg.version != meta.latest;
            (Some(meta.latest.clone()), update)
        }
        _ => (None, false),
    };

    Ok(ReverbStatusResponse {
        status,
        startup_error: startup_error.clone(),
        config,
        latest_version,
        update_available,
    })
}

/// Installs Reverb.
#[tauri::command]
pub async fn install_reverb(
    state: State<'_, AppState>,
    app: tauri::AppHandle,
    port: Option<u16>,
    auto_start: Option<bool>,
) -> Result<ReverbStatusResponse> {
    let pool = &state.db;

    // Check if already installed
    if repository::is_installed(pool).await? {
        return Err(AppError::ServiceAlreadyRunning("Reverb".to_string()));
    }

    // Fetch metadata
    let metadata = download::fetch_metadata().await?;

    // Download and extract
    download::download_and_extract(&app, &metadata).await?;

    // Register in database
    let config = ReverbConfig {
        version: metadata.latest.clone(),
        port: port.unwrap_or(REVERB_DEFAULT_PORT),
        auto_start: auto_start.unwrap_or(true),
        installed_at: chrono::Utc::now().to_rfc3339(),
    };
    repository::register(pool, &config).await?;

    // Store metadata
    {
        let mut meta = state.reverb_metadata.write().await;
        *meta = Some(metadata);
    }

    info!("[Reverb] Installed version {}", config.version);

    regenerate_caddyfile(pool, Some(config.port)).await;
    if state.running_caddy.read().await.is_some() {
        let _ = caddy::reload_caddy_internal().await;
    }

    // Auto-start if requested (like datastore services)
    if config.auto_start {
        let mode = get_dev_mode(pool).await?;
        if mode != DevMode::Docker {
            if let Err(e) = manager::start_reverb_internal(
                app,
                pool,
                state.running_reverb.clone(),
                state.reverb_logs.clone(),
            )
            .await
            {
                log::warn!("[Reverb] Auto-start after installation failed: {}", e);
            }
        }
    }

    get_reverb_status(state).await
}

/// Removes Reverb.
#[tauri::command]
pub async fn remove_reverb(state: State<'_, AppState>) -> Result<()> {
    let pool = &state.db;

    // Stop if running
    if state.running_reverb.read().await.is_some() {
        manager::stop_reverb_internal(state.running_reverb.clone()).await;
    }

    // Remove from database
    repository::unregister(pool).await?;

    // Remove files
    download::remove_installation().await?;

    info!("[Reverb] Removed");

    regenerate_caddyfile(pool, None).await;
    if state.running_caddy.read().await.is_some() {
        let _ = caddy::reload_caddy_internal().await;
    }

    Ok(())
}

/// Starts Reverb.
#[tauri::command]
pub async fn start_reverb(state: State<'_, AppState>, app: tauri::AppHandle) -> Result<()> {
    let pool = &state.db;

    // Check Docker mode
    let mode = get_dev_mode(pool).await?;
    if mode == DevMode::Docker {
        return Err(AppError::ServiceInitFailed(
            "Reverb is not available in Docker mode. Each project manages its own Reverb via docker-compose.".to_string(),
        ));
    }

    // Check if installed
    if !repository::is_installed(pool).await? {
        return Err(AppError::ServiceNotFound("Reverb not installed".to_string()));
    }

    // Clear startup error
    {
        let mut err = state.reverb_startup_error.write().await;
        *err = None;
    }

    manager::start_reverb_internal(
        app,
        pool,
        state.running_reverb.clone(),
        state.reverb_logs.clone(),
    )
    .await
}

/// Stops Reverb.
#[tauri::command]
pub async fn stop_reverb(state: State<'_, AppState>) -> Result<()> {
    manager::stop_reverb_internal(state.running_reverb.clone()).await;
    Ok(())
}

/// Updates Reverb configuration.
#[tauri::command]
pub async fn update_reverb_config(
    state: State<'_, AppState>,
    app: tauri::AppHandle,
    port: u16,
    auto_start: bool,
) -> Result<()> {
    let pool = &state.db;

    // Check if installed
    if !repository::is_installed(pool).await? {
        return Err(AppError::ServiceNotFound("Reverb not installed".to_string()));
    }

    // If Reverb is running and port changed, need to restart
    let needs_restart = state
        .running_reverb
        .read()
        .await
        .as_ref()
        .map(|r| r.port != port)
        .unwrap_or(false);

    repository::update_config(pool, port, auto_start).await?;

    regenerate_caddyfile(pool, Some(port)).await;
    if state.running_caddy.read().await.is_some() {
        let _ = caddy::reload_caddy_internal().await;
    }

    // Restart Reverb if port changed and it was running
    if needs_restart {
        info!("[Reverb] Port changed, restarting with new port {}", port);
        manager::stop_reverb_internal(state.running_reverb.clone()).await;
        manager::start_reverb_internal(
            app,
            pool,
            state.running_reverb.clone(),
            state.reverb_logs.clone(),
        )
        .await?;
    }

    Ok(())
}

/// Gets the buffered Reverb logs.
#[tauri::command]
pub fn get_reverb_logs(state: State<'_, AppState>) -> Vec<String> {
    state
        .reverb_logs
        .read()
        .map(|logs| logs.iter().cloned().collect())
        .unwrap_or_default()
}

/// Clears the buffered Reverb logs.
#[tauri::command]
pub fn clear_reverb_logs(state: State<'_, AppState>) {
    if let Ok(mut logs) = state.reverb_logs.write() {
        logs.clear();
    }
}

/// Checks for Reverb updates.
#[tauri::command]
pub async fn check_reverb_update(state: State<'_, AppState>) -> Result<Option<String>> {
    let pool = &state.db;

    let config = match repository::get_config(pool).await? {
        Some(c) => c,
        None => return Ok(None),
    };

    let metadata = download::fetch_metadata().await?;

    // Store metadata
    {
        let mut meta = state.reverb_metadata.write().await;
        *meta = Some(metadata.clone());
    }

    if config.version != metadata.latest {
        Ok(Some(metadata.latest))
    } else {
        Ok(None)
    }
}

/// Updates Reverb to the latest version.
#[tauri::command]
pub async fn update_reverb(state: State<'_, AppState>, app: tauri::AppHandle) -> Result<ReverbStatusResponse> {
    let pool = &state.db;

    // Check if installed
    if !repository::is_installed(pool).await? {
        return Err(AppError::ServiceNotFound("Reverb not installed".to_string()));
    }

    // Get current config
    let config = repository::get_config(pool)
        .await?
        .ok_or_else(|| AppError::ServiceNotFound("Reverb config not found".to_string()))?;

    // Stop if running
    let was_running = state.running_reverb.read().await.is_some();
    if was_running {
        manager::stop_reverb_internal(state.running_reverb.clone()).await;
    }

    // Fetch metadata and download
    let metadata = download::fetch_metadata().await?;
    download::download_and_extract(&app, &metadata).await?;

    // Update version in database
    repository::update_version(pool, &metadata.latest).await?;

    // Store metadata
    {
        let mut meta = state.reverb_metadata.write().await;
        *meta = Some(metadata.clone());
    }

    info!("[Reverb] Updated to version {}", metadata.latest);

    // Restart if was running
    if was_running && config.auto_start {
        let _ = manager::start_reverb_internal(
            app,
            pool,
            state.running_reverb.clone(),
            state.reverb_logs.clone(),
        )
        .await;
    }

    get_reverb_status(state).await
}

/// Refreshes Reverb metadata from server.
#[tauri::command]
pub async fn refresh_reverb_metadata(state: State<'_, AppState>) -> Result<()> {
    let metadata = download::fetch_metadata().await?;

    {
        let mut meta = state.reverb_metadata.write().await;
        *meta = Some(metadata);
    }

    Ok(())
}
