//! Tauri commands for Typesense management.

use super::model::{TypesenseConfig, TypesenseStatus, TypesenseStatusResponse, TYPESENSE_DEFAULT_PORT};
use super::{download, manager, repository};
use crate::domain::services::caddy;
use crate::domain::settings::repository::get_dev_mode;
use crate::domain::settings::DevMode;
use crate::error::{AppError, Result};
use crate::AppState;
use log::info;
use tauri::State;

/// Gets the current Typesense status.
#[tauri::command]
pub async fn get_typesense_status(state: State<'_, AppState>) -> Result<TypesenseStatusResponse> {
    let pool = &state.db;
    let running = state.running_typesense.read().await;
    let startup_error = state.typesense_startup_error.read().await;
    let metadata = state.typesense_metadata.read().await;

    let config = repository::get_config(pool).await?;

    let status = match (&config, running.is_some()) {
        (None, _) => TypesenseStatus::NotInstalled,
        (Some(_), true) => TypesenseStatus::Running,
        (Some(_), false) => TypesenseStatus::Stopped,
    };

    let (latest_version, update_available) = match (&config, &*metadata) {
        (Some(cfg), Some(meta)) => {
            let update = cfg.version != meta.latest;
            (Some(meta.latest.clone()), update)
        }
        _ => (None, false),
    };

    Ok(TypesenseStatusResponse {
        status,
        startup_error: startup_error.clone(),
        config,
        latest_version,
        update_available,
    })
}

/// Installs Typesense.
#[tauri::command]
pub async fn install_typesense(
    state: State<'_, AppState>,
    app: tauri::AppHandle,
    port: Option<u16>,
    auto_start: Option<bool>,
) -> Result<TypesenseStatusResponse> {
    let pool = &state.db;

    // Check if already installed
    if repository::is_installed(pool).await? {
        return Err(AppError::ServiceAlreadyRunning("Typesense".to_string()));
    }

    // Fetch metadata
    let metadata = download::fetch_metadata().await?;

    // Download and extract
    download::download_and_extract(&app, &metadata).await?;

    // Register in database
    let typesense_config = TypesenseConfig {
        version: metadata.latest.clone(),
        port: port.unwrap_or(TYPESENSE_DEFAULT_PORT),
        auto_start: auto_start.unwrap_or(true),
        installed_at: chrono::Utc::now().to_rfc3339(),
    };
    repository::register(pool, &typesense_config).await?;

    // Store metadata
    {
        let mut meta = state.typesense_metadata.write().await;
        *meta = Some(metadata);
    }

    info!("[Typesense] Installed version {}", typesense_config.version);

    // Regenerate Caddyfile to include Typesense
    caddy::regenerate_main_caddyfile(pool).await;

    // Reload Caddy if running
    if state.running_caddy.read().await.is_some() {
        let _ = caddy::reload_caddy_internal().await;
    }

    // Auto-start if requested
    if typesense_config.auto_start {
        let mode = get_dev_mode(pool).await?;
        if mode != DevMode::Docker {
            if let Err(e) = manager::start_typesense_internal(
                app.clone(),
                pool,
                state.running_typesense.clone(),
                state.typesense_logs.clone(),
            )
            .await
            {
                log::warn!("[Typesense] Auto-start after installation failed: {}", e);
            }
        }
    }

    get_typesense_status(state).await
}

/// Removes Typesense.
#[tauri::command]
pub async fn remove_typesense(state: State<'_, AppState>) -> Result<()> {
    let pool = &state.db;

    // Stop if running
    if state.running_typesense.read().await.is_some() {
        manager::stop_typesense_internal(state.running_typesense.clone()).await;
    }

    // Remove from database
    repository::unregister(pool).await?;

    // Remove files
    download::remove_installation().await?;

    info!("[Typesense] Removed");

    // Regenerate Caddyfile without Typesense
    caddy::regenerate_main_caddyfile(pool).await;

    // Reload Caddy if running
    if state.running_caddy.read().await.is_some() {
        let _ = caddy::reload_caddy_internal().await;
    }

    Ok(())
}

/// Starts Typesense.
#[tauri::command]
pub async fn start_typesense(state: State<'_, AppState>, app: tauri::AppHandle) -> Result<()> {
    let pool = &state.db;

    // Check Docker mode
    let mode = get_dev_mode(pool).await?;
    if mode == DevMode::Docker {
        return Err(AppError::ServiceInitFailed(
            "Typesense is not available in Docker mode. Each project manages its own search server via docker-compose.".to_string(),
        ));
    }

    // Check if installed
    if !repository::is_installed(pool).await? {
        return Err(AppError::ServiceNotFound(
            "Typesense not installed".to_string(),
        ));
    }

    // Clear startup error
    {
        let mut err = state.typesense_startup_error.write().await;
        *err = None;
    }

    // Start Typesense
    manager::start_typesense_internal(
        app,
        pool,
        state.running_typesense.clone(),
        state.typesense_logs.clone(),
    )
    .await
}

/// Stops Typesense.
#[tauri::command]
pub async fn stop_typesense(state: State<'_, AppState>) -> Result<()> {
    manager::stop_typesense_internal(state.running_typesense.clone()).await;
    Ok(())
}

/// Updates Typesense configuration.
#[tauri::command]
pub async fn update_typesense_config(
    state: State<'_, AppState>,
    app: tauri::AppHandle,
    port: u16,
    auto_start: bool,
) -> Result<()> {
    let pool = &state.db;

    // Check if Typesense is running and if port changed
    let needs_restart = state
        .running_typesense
        .read()
        .await
        .as_ref()
        .map(|r| r.port != port)
        .unwrap_or(false);

    repository::update_config(pool, port, auto_start).await?;

    // Regenerate Caddyfile with new port
    caddy::regenerate_main_caddyfile(pool).await;

    // Reload Caddy if running
    if state.running_caddy.read().await.is_some() {
        let _ = caddy::reload_caddy_internal().await;
    }

    // Restart Typesense if port changed and it was running
    if needs_restart {
        info!("[Typesense] Port changed, restarting with new port {}", port);
        manager::stop_typesense_internal(state.running_typesense.clone()).await;
        manager::start_typesense_internal(
            app,
            pool,
            state.running_typesense.clone(),
            state.typesense_logs.clone(),
        )
        .await?;
    }

    Ok(())
}

/// Gets the buffered Typesense logs.
#[tauri::command]
pub fn get_typesense_logs(state: State<'_, AppState>) -> Vec<String> {
    state
        .typesense_logs
        .read()
        .map(|logs| logs.iter().cloned().collect())
        .unwrap_or_default()
}

/// Clears the buffered Typesense logs.
#[tauri::command]
pub fn clear_typesense_logs(state: State<'_, AppState>) {
    if let Ok(mut logs) = state.typesense_logs.write() {
        logs.clear();
    }
}

/// Checks for Typesense updates.
#[tauri::command]
pub async fn check_typesense_update(state: State<'_, AppState>) -> Result<Option<String>> {
    let pool = &state.db;

    let config = match repository::get_config(pool).await? {
        Some(c) => c,
        None => return Ok(None),
    };

    let metadata = download::fetch_metadata().await?;

    // Store metadata
    {
        let mut meta = state.typesense_metadata.write().await;
        *meta = Some(metadata.clone());
    }

    if config.version != metadata.latest {
        Ok(Some(metadata.latest))
    } else {
        Ok(None)
    }
}

/// Updates Typesense to the latest version.
#[tauri::command]
pub async fn update_typesense(
    state: State<'_, AppState>,
    app: tauri::AppHandle,
) -> Result<TypesenseStatusResponse> {
    let pool = &state.db;

    // Check if installed
    if !repository::is_installed(pool).await? {
        return Err(AppError::ServiceNotFound(
            "Typesense not installed".to_string(),
        ));
    }

    // Get current config
    let config = repository::get_config(pool)
        .await?
        .ok_or_else(|| AppError::ServiceNotFound("Typesense config not found".to_string()))?;

    // Stop if running
    let was_running = state.running_typesense.read().await.is_some();
    if was_running {
        manager::stop_typesense_internal(state.running_typesense.clone()).await;
    }

    // Fetch metadata and download
    let metadata = download::fetch_metadata().await?;
    download::download_and_extract(&app, &metadata).await?;

    // Update version in database
    repository::update_version(pool, &metadata.latest).await?;

    // Store metadata
    {
        let mut meta = state.typesense_metadata.write().await;
        *meta = Some(metadata.clone());
    }

    info!("[Typesense] Updated to version {}", metadata.latest);

    // Restart if was running
    if was_running && config.auto_start {
        let _ = manager::start_typesense_internal(
            app,
            pool,
            state.running_typesense.clone(),
            state.typesense_logs.clone(),
        )
        .await;
    }

    get_typesense_status(state).await
}

/// Refreshes Typesense metadata from server.
#[tauri::command]
pub async fn refresh_typesense_metadata(state: State<'_, AppState>) -> Result<()> {
    let metadata = download::fetch_metadata().await?;

    {
        let mut meta = state.typesense_metadata.write().await;
        *meta = Some(metadata);
    }

    Ok(())
}
