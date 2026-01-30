//! Mode switching logic.

use log::{error, info};
use sqlx::SqlitePool;
use tauri::{AppHandle, Emitter, Manager};

use crate::domain::services::{caddy, datastore, php, traefik};
use crate::domain::settings::repository::{get_dev_mode, update_dev_mode};
use crate::domain::settings::DevMode;
use crate::error::{AppError, Result};
use crate::AppState;

use super::docker::{check_compose_available, check_docker_installed, check_docker_running};
use super::model::ModeStatus;

/// Gets the current mode from settings.
pub async fn get_current_mode(pool: &SqlitePool) -> DevMode {
    get_dev_mode(pool).await.unwrap_or_default()
}

/// Gets the complete mode status for the frontend.
pub async fn get_mode_status(app: &AppHandle, pool: &SqlitePool) -> Result<ModeStatus> {
    let state = app.state::<AppState>();
    let current_mode = get_current_mode(pool).await;

    let caddy_running = state.running_caddy.read().await.is_some();
    let traefik_running = *state.traefik_running.read().await;

    Ok(ModeStatus {
        current_mode,
        docker_available: check_docker_installed(),
        docker_running: check_docker_running(),
        compose_available: check_compose_available(),
        traefik_running,
        caddy_running,
    })
}

/// Switches to Docker mode.
///
/// 1. Verify Docker is available and running
/// 2. Stop native services (Caddy, PHP-FPM, Datastore)
/// 3. Start Traefik container
/// 4. Persist mode to database
/// 5. Emit mode:changed event
pub async fn switch_to_docker(app: &AppHandle, pool: &SqlitePool) -> Result<()> {
    info!("[Mode] Switching to Docker mode...");

    // 1. Verify Docker availability
    if !check_docker_installed() {
        return Err(AppError::DockerNotInstalled);
    }
    if !check_docker_running() {
        return Err(AppError::DockerNotRunning);
    }
    if !check_compose_available() {
        return Err(AppError::DockerComposeNotAvailable);
    }

    let state = app.state::<AppState>();

    // 2. Stop native services in order: Caddy -> PHP-FPM -> Datastore
    info!("[Mode] Stopping native services...");

    // Stop Caddy first (it depends on PHP-FPM being available)
    caddy::stop_caddy_internal(state.running_caddy.clone()).await;

    // Stop PHP-FPM
    php::stop_all_fpm_internal(state.running_fpm.clone()).await;

    // Stop datastore services
    datastore::stop_all_services(state.running_services.clone()).await;

    // 3. Ensure PKI is ready (same certs for Traefik)
    if let Err(e) = caddy::pki::ensure_pki_ready() {
        error!("[Mode] PKI setup failed: {}", e);
        // Continue anyway - will fail with HTTPS but might work
    }

    // 4. Start Traefik
    info!("[Mode] Starting Traefik...");
    traefik::start_traefik(app).await?;

    // 5. Persist mode
    update_dev_mode(pool, DevMode::Docker).await?;

    // 6. Emit event
    let _ = app.emit("mode:changed", DevMode::Docker);

    info!("[Mode] Successfully switched to Docker mode");
    Ok(())
}

/// Switches to Native mode.
///
/// 1. Stop Traefik container
/// 2. Start native services (Caddy, PHP-FPM, Datastore)
/// 3. Persist mode to database
/// 4. Emit mode:changed event
pub async fn switch_to_native(app: &AppHandle, pool: &SqlitePool) -> Result<()> {
    info!("[Mode] Switching to Native mode...");

    // 1. Stop Traefik
    info!("[Mode] Stopping Traefik...");
    if let Err(e) = traefik::stop_traefik(app).await {
        error!("[Mode] Failed to stop Traefik: {}", e);
        // Continue anyway - ports might be free
    }

    // 2. Ensure PKI is ready
    if let Err(e) = caddy::pki::ensure_pki_ready() {
        error!("[Mode] PKI setup failed: {}", e);
    }

    // 3. Start native services
    info!("[Mode] Starting native services...");
    start_native_services(app, pool).await;

    // 4. Persist mode
    update_dev_mode(pool, DevMode::Native).await?;

    // 5. Emit event
    let _ = app.emit("mode:changed", DevMode::Native);

    info!("[Mode] Successfully switched to Native mode");
    Ok(())
}

/// Starts all native services (extracted from startup.rs for reuse).
pub async fn start_native_services(app: &AppHandle, pool: &SqlitePool) {
    use crate::domain::services::startup::{
        start_caddy_services, start_datastore_services, start_php_fpm,
    };

    let state = app.state::<AppState>();

    // Start Caddy and PHP-FPM in parallel
    let caddy_handle = {
        let app = app.clone();
        let pool = pool.clone();
        let running_caddy = state.running_caddy.clone();
        let caddy_startup_error = state.caddy_startup_error.clone();
        let caddy_logs = state.caddy_logs.clone();
        tokio::spawn(async move {
            start_caddy_services(app, &pool, running_caddy, caddy_startup_error, caddy_logs).await
        })
    };

    let php_handle = {
        let pool = pool.clone();
        let running_fpm = state.running_fpm.clone();
        tokio::spawn(async move { start_php_fpm(&pool, running_fpm).await })
    };

    let datastore_handle = {
        let app = app.clone();
        let pool = pool.clone();
        let running_services = state.running_services.clone();
        let service_logs = state.service_logs.clone();
        let startup_errors = state.datastore_startup_errors.clone();
        tokio::spawn(async move {
            start_datastore_services(&app, &pool, running_services, service_logs, startup_errors)
                .await
        })
    };

    // Wait for all to complete
    let _ = tokio::join!(caddy_handle, php_handle, datastore_handle);
}
