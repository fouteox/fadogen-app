//! Mode switching logic.

use log::{error, info};
use sqlx::SqlitePool;
use tauri::{AppHandle, Emitter, Manager};

use crate::domain::services::{
    caddy, datastore, garage, mailpit, php, port_check, reverb, startup, traefik, typesense,
};
use crate::domain::settings::repository::{get_dev_mode, update_dev_mode};
use crate::domain::settings::DevMode;
use crate::error::{AppError, Result};
use crate::shared::constants::events;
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

    let caddy_running = state.caddy.running.read().await.is_some();
    let traefik_running = *state.traefik.running.read().await;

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

    // 2. Persist mode early so background tasks see the correct mode
    update_dev_mode(pool, DevMode::Docker).await?;

    let state = app.state::<AppState>();

    // 3. Stop all native services
    info!("[Mode] Stopping native services...");

    // Stop Caddy first (it depends on PHP-FPM being available)
    caddy::stop_caddy_internal(state.caddy.running.clone()).await;

    // Stop PHP-FPM
    php::stop_all_fpm_internal(state.php.running_fpm.clone()).await;

    // Stop datastore services
    datastore::stop_all_services(state.datastore.running_services.clone()).await;

    // Stop Mailpit (uses ports 1025, 8025 - same as Docker containers)
    mailpit::stop_mailpit_internal(state.mailpit.running.clone()).await;

    // Stop Reverb, Garage, and Typesense
    reverb::stop_reverb_internal(state.reverb.running.clone()).await;
    garage::stop_garage_internal(state.garage.running.clone()).await;
    typesense::stop_typesense_internal(state.typesense.running.clone()).await;

    // Wait for Mailpit port to be released (OS may take time to free the port)
    port_check::wait_for_port_release(1025, std::time::Duration::from_secs(5)).await;

    // 4. Ensure PKI is ready (same certs for Traefik)
    let caddy_binary = crate::infrastructure::paths::caddy_binary_path()?;
    if let Err(e) = caddy::pki::ensure_pki_ready(&caddy_binary) {
        error!("[Mode] PKI setup failed: {}", e);
        // Continue anyway - will fail with HTTPS but might work
    }

    // 5. Start Traefik
    info!("[Mode] Starting Traefik...");
    traefik::start_traefik(app).await?;

    // 6. Emit event
    let _ = app.emit(events::MODE_CHANGED, DevMode::Docker);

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

    // 1. Persist mode early so background tasks see the correct mode
    update_dev_mode(pool, DevMode::Native).await?;

    // 2. Stop Traefik
    info!("[Mode] Stopping Traefik...");
    if let Err(e) = traefik::stop_traefik(app).await {
        error!("[Mode] Failed to stop Traefik: {}", e);
        // Continue anyway - ports might be free
    }

    // 3. Ensure PKI is ready
    let caddy_binary = crate::infrastructure::paths::caddy_binary_path()?;
    if let Err(e) = caddy::pki::ensure_pki_ready(&caddy_binary) {
        error!("[Mode] PKI setup failed: {}", e);
    }

    // 4. Start native services
    info!("[Mode] Starting native services...");
    startup::start_native_services(app).await;

    // 5. Emit event
    let _ = app.emit(events::MODE_CHANGED, DevMode::Native);

    info!("[Mode] Successfully switched to Native mode");
    Ok(())
}
