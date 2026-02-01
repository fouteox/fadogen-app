//! Tauri commands for Garage management.

use super::model::{GarageConfig, GarageStatus, GarageStatusResponse, GARAGE_DEFAULT_S3_PORT};
use super::{config, download, initializer, manager, repository};
use crate::domain::services::caddy;
use crate::domain::settings::repository::get_dev_mode;
use crate::domain::settings::DevMode;
use crate::error::{AppError, Result};
use crate::AppState;
use log::info;
use sqlx::SqlitePool;
use tauri::State;

/// Gets the current Garage status.
#[tauri::command]
pub async fn get_garage_status(state: State<'_, AppState>) -> Result<GarageStatusResponse> {
    let pool = &state.db;
    let running = state.running_garage.read().await;
    let startup_error = state.garage_startup_error.read().await;
    let metadata = state.garage_metadata.read().await;

    let config = repository::get_config(pool).await?;

    let status = match (&config, running.is_some()) {
        (None, _) => GarageStatus::NotInstalled,
        (Some(_), true) => GarageStatus::Running,
        (Some(_), false) => GarageStatus::Stopped,
    };

    let (latest_version, update_available) = match (&config, &*metadata) {
        (Some(cfg), Some(meta)) => {
            let update = cfg.version != meta.latest;
            (Some(meta.latest.clone()), update)
        }
        _ => (None, false),
    };

    Ok(GarageStatusResponse {
        status,
        startup_error: startup_error.clone(),
        config,
        latest_version,
        update_available,
    })
}

/// Installs Garage.
#[tauri::command]
pub async fn install_garage(
    state: State<'_, AppState>,
    app: tauri::AppHandle,
    s3_port: Option<u16>,
    auto_start: Option<bool>,
) -> Result<GarageStatusResponse> {
    let pool = &state.db;

    // Check if already installed
    if repository::is_installed(pool).await? {
        return Err(AppError::ServiceAlreadyRunning("Garage".to_string()));
    }

    // Fetch metadata
    let metadata = download::fetch_metadata().await?;

    // Download and extract
    download::download_and_extract(&app, &metadata).await?;

    // Generate RPC secret
    let rpc_secret = config::generate_rpc_secret();
    let port = s3_port.unwrap_or(GARAGE_DEFAULT_S3_PORT);

    // Generate config file
    config::generate_config(port, &rpc_secret)?;

    // Register in database
    let garage_config = GarageConfig {
        version: metadata.latest.clone(),
        s3_port: port,
        auto_start: auto_start.unwrap_or(true),
        is_initialized: false,
        rpc_secret,
        installed_at: chrono::Utc::now().to_rfc3339(),
    };
    repository::register(pool, &garage_config).await?;

    // Store metadata
    {
        let mut meta = state.garage_metadata.write().await;
        *meta = Some(metadata);
    }

    info!("[Garage] Installed version {}", garage_config.version);

    // Regenerate Caddyfile to include Garage
    regenerate_caddyfile(pool, Some(port)).await;

    // Reload Caddy if running
    if state.running_caddy.read().await.is_some() {
        let _ = caddy::reload_caddy_internal().await;
    }

    // Auto-start if requested
    if garage_config.auto_start {
        let mode = get_dev_mode(pool).await?;
        if mode != DevMode::Docker {
            if let Err(e) = manager::start_garage_internal(
                app.clone(),
                pool,
                state.running_garage.clone(),
                state.garage_logs.clone(),
            )
            .await
            {
                log::warn!("[Garage] Auto-start after installation failed: {}", e);
            } else {
                // Initialize cluster after first start
                if let Err(e) = initializer::initialize_cluster().await {
                    log::error!("[Garage] Cluster initialization failed: {}", e);
                    // Stop Garage if initialization fails
                    manager::stop_garage_internal(state.running_garage.clone()).await;
                    return Err(e);
                }
                // Mark as initialized
                repository::mark_initialized(pool).await?;
            }
        }
    }

    get_garage_status(state).await
}

/// Removes Garage.
#[tauri::command]
pub async fn remove_garage(state: State<'_, AppState>) -> Result<()> {
    let pool = &state.db;

    // Stop if running
    if state.running_garage.read().await.is_some() {
        manager::stop_garage_internal(state.running_garage.clone()).await;
    }

    // Remove from database
    repository::unregister(pool).await?;

    // Remove files
    download::remove_installation().await?;

    info!("[Garage] Removed");

    // Regenerate Caddyfile without Garage
    regenerate_caddyfile(pool, None).await;

    // Reload Caddy if running
    if state.running_caddy.read().await.is_some() {
        let _ = caddy::reload_caddy_internal().await;
    }

    Ok(())
}

/// Starts Garage.
#[tauri::command]
pub async fn start_garage(state: State<'_, AppState>, app: tauri::AppHandle) -> Result<()> {
    let pool = &state.db;

    // Check Docker mode
    let mode = get_dev_mode(pool).await?;
    if mode == DevMode::Docker {
        return Err(AppError::ServiceInitFailed(
            "Garage is not available in Docker mode. Each project manages its own storage via docker-compose.".to_string(),
        ));
    }

    // Check if installed
    if !repository::is_installed(pool).await? {
        return Err(AppError::ServiceNotFound("Garage not installed".to_string()));
    }

    // Clear startup error
    {
        let mut err = state.garage_startup_error.write().await;
        *err = None;
    }

    // Get config to check initialization status
    let config = repository::get_config(pool)
        .await?
        .ok_or_else(|| AppError::ServiceNotFound("Garage config not found".to_string()))?;

    // Start Garage
    manager::start_garage_internal(
        app,
        pool,
        state.running_garage.clone(),
        state.garage_logs.clone(),
    )
    .await?;

    // Initialize cluster if needed
    if !config.is_initialized {
        if let Err(e) = initializer::initialize_cluster().await {
            log::error!("[Garage] Cluster initialization failed: {}", e);
            // Store error but don't stop the service
            let mut err = state.garage_startup_error.write().await;
            *err = serde_json::to_value(&e).ok();
            return Err(e);
        }
        // Mark as initialized
        repository::mark_initialized(pool).await?;
    }

    Ok(())
}

/// Stops Garage.
#[tauri::command]
pub async fn stop_garage(state: State<'_, AppState>) -> Result<()> {
    manager::stop_garage_internal(state.running_garage.clone()).await;
    Ok(())
}

/// Updates Garage configuration.
#[tauri::command]
pub async fn update_garage_config(
    state: State<'_, AppState>,
    app: tauri::AppHandle,
    s3_port: u16,
    auto_start: bool,
) -> Result<()> {
    let pool = &state.db;

    // Check if installed
    if !repository::is_installed(pool).await? {
        return Err(AppError::ServiceNotFound("Garage not installed".to_string()));
    }

    // Get current config for rpc_secret
    let current_config = repository::get_config(pool)
        .await?
        .ok_or_else(|| AppError::ServiceNotFound("Garage config not found".to_string()))?;

    // If port changed, need to regenerate config and restart
    let port_changed = current_config.s3_port != s3_port;

    repository::update_config(pool, s3_port, auto_start).await?;

    if port_changed {
        // Regenerate config file with new port
        config::generate_config(s3_port, &current_config.rpc_secret)?;

        // Regenerate Caddyfile with new port
        regenerate_caddyfile(pool, Some(s3_port)).await;

        // Reload Caddy if running
        if state.running_caddy.read().await.is_some() {
            let _ = caddy::reload_caddy_internal().await;
        }

        // Restart Garage if it was running
        if state.running_garage.read().await.is_some() {
            info!("[Garage] Port changed, restarting with new port {}", s3_port);
            manager::stop_garage_internal(state.running_garage.clone()).await;
            manager::start_garage_internal(
                app,
                pool,
                state.running_garage.clone(),
                state.garage_logs.clone(),
            )
            .await?;
        }
    }

    Ok(())
}

/// Gets the buffered Garage logs.
#[tauri::command]
pub fn get_garage_logs(state: State<'_, AppState>) -> Vec<String> {
    state
        .garage_logs
        .read()
        .map(|logs| logs.iter().cloned().collect())
        .unwrap_or_default()
}

/// Clears the buffered Garage logs.
#[tauri::command]
pub fn clear_garage_logs(state: State<'_, AppState>) {
    if let Ok(mut logs) = state.garage_logs.write() {
        logs.clear();
    }
}

/// Checks for Garage updates.
#[tauri::command]
pub async fn check_garage_update(state: State<'_, AppState>) -> Result<Option<String>> {
    let pool = &state.db;

    let config = match repository::get_config(pool).await? {
        Some(c) => c,
        None => return Ok(None),
    };

    let metadata = download::fetch_metadata().await?;

    // Store metadata
    {
        let mut meta = state.garage_metadata.write().await;
        *meta = Some(metadata.clone());
    }

    if config.version != metadata.latest {
        Ok(Some(metadata.latest))
    } else {
        Ok(None)
    }
}

/// Updates Garage to the latest version.
#[tauri::command]
pub async fn update_garage(
    state: State<'_, AppState>,
    app: tauri::AppHandle,
) -> Result<GarageStatusResponse> {
    let pool = &state.db;

    // Check if installed
    if !repository::is_installed(pool).await? {
        return Err(AppError::ServiceNotFound("Garage not installed".to_string()));
    }

    // Get current config
    let config = repository::get_config(pool)
        .await?
        .ok_or_else(|| AppError::ServiceNotFound("Garage config not found".to_string()))?;

    // Stop if running
    let was_running = state.running_garage.read().await.is_some();
    if was_running {
        manager::stop_garage_internal(state.running_garage.clone()).await;
    }

    // Fetch metadata and download
    let metadata = download::fetch_metadata().await?;
    download::download_and_extract(&app, &metadata).await?;

    // Update version in database
    repository::update_version(pool, &metadata.latest).await?;

    // Store metadata
    {
        let mut meta = state.garage_metadata.write().await;
        *meta = Some(metadata.clone());
    }

    info!("[Garage] Updated to version {}", metadata.latest);

    // Restart if was running
    if was_running && config.auto_start {
        let _ = manager::start_garage_internal(
            app,
            pool,
            state.running_garage.clone(),
            state.garage_logs.clone(),
        )
        .await;
    }

    get_garage_status(state).await
}

/// Refreshes Garage metadata from server.
#[tauri::command]
pub async fn refresh_garage_metadata(state: State<'_, AppState>) -> Result<()> {
    let metadata = download::fetch_metadata().await?;

    {
        let mut meta = state.garage_metadata.write().await;
        *meta = Some(metadata);
    }

    Ok(())
}

/// Regenerates the main Caddyfile with current Reverb and Garage ports.
async fn regenerate_caddyfile(pool: &SqlitePool, garage_s3_port: Option<u16>) {
    let Ok(default_php) = crate::infrastructure::db::get_default_php_version(pool).await else {
        log::warn!("[Garage] Failed to get default PHP version");
        return;
    };

    let reverb_port = super::super::reverb::repository::get_config(pool)
        .await
        .ok()
        .flatten()
        .map(|c| c.port);

    if let Err(e) = caddy::generate_main_caddyfile(&default_php, reverb_port, garage_s3_port) {
        log::warn!("[Garage] Failed to regenerate Caddyfile: {}", e);
    }
}
