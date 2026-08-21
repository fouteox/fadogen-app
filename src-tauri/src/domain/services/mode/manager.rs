//! Mode switching logic.

use log::{error, info};
use sqlx::SqlitePool;
use std::process::Child;
use std::sync::Arc;
use tokio::sync::RwLock;

use crate::domain::services::caddy::RunningCaddy;
use crate::domain::services::core::port_check;
use crate::domain::services::core::process::stop_service;
use crate::domain::services::error::{Result, ServiceError};
use crate::domain::services::{caddy, datastore, garage, mailpit, php, reverb, traefik, typesense};
use crate::domain::settings::DevMode;
use crate::domain::settings::repository::{get_dev_mode, update_dev_mode};
use crate::shared::constants::events;
use crate::shared::event_emitter::EventEmitter;
use crate::shared::events as typed_events;

use super::docker::{check_compose_available, check_docker_installed, check_docker_running};
use super::model::{ModeStatus, NativeStopHandles};

/// Gets the current mode from settings.
///
/// A DB read failure is logged (not silently swallowed) before falling back to
/// the default, so a broken read does not pass unnoticed as a genuine Native mode.
pub async fn get_current_mode(pool: &SqlitePool) -> DevMode {
    match get_dev_mode(pool).await {
        Ok(mode) => mode,
        Err(e) => {
            log::warn!("[Mode] Failed to read dev mode, falling back to default: {e}");
            DevMode::default()
        }
    }
}

/// Gets the complete mode status for the frontend.
pub async fn get_mode_status(
    caddy_running: &RwLock<Option<RunningCaddy>>,
    traefik_running: &RwLock<bool>,
    pool: &SqlitePool,
) -> Result<ModeStatus> {
    let current_mode = get_current_mode(pool).await;

    let caddy_running = caddy_running.read().await.is_some();
    let traefik_running = *traefik_running.read().await;

    Ok(ModeStatus {
        current_mode,
        docker_available: check_docker_installed().await,
        docker_running: check_docker_running().await,
        compose_available: check_compose_available().await,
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
pub async fn switch_to_docker(
    native: &NativeStopHandles,
    traefik_running: Arc<RwLock<bool>>,
    traefik_logs: Arc<parking_lot::RwLock<std::collections::VecDeque<String>>>,
    traefik_log_process: Arc<RwLock<Option<Child>>>,
    emitter: &EventEmitter,
    pool: &SqlitePool,
) -> Result<()> {
    info!("[Mode] Switching to Docker mode...");

    // 1. Verify Docker availability
    if !check_docker_installed().await {
        return Err(ServiceError::DockerNotInstalled);
    }
    if !check_docker_running().await {
        return Err(ServiceError::DockerNotRunning);
    }
    if !check_compose_available().await {
        return Err(ServiceError::DockerComposeNotAvailable);
    }

    // 2. Persist mode early so background tasks see the correct mode
    update_dev_mode(pool, DevMode::Docker).await?;

    // 3. Stop all native services
    info!("[Mode] Stopping native services...");

    // Stop Caddy first (it depends on PHP-FPM being available)
    caddy::stop_caddy_internal(native.caddy.clone()).await;

    // Stop PHP-FPM
    php::stop_all_fpm_internal(native.php_fpm.clone()).await;

    // Stop datastore services
    datastore::stop_all_services(native.datastore.clone()).await;

    // Stop Mailpit (uses ports 1025, 8025 - same as Docker containers)
    stop_service(native.mailpit.clone(), mailpit::SERVICE).await;

    // Stop Reverb, Garage, and Typesense
    stop_service(native.reverb.clone(), reverb::SERVICE).await;
    stop_service(native.garage.clone(), garage::SERVICE).await;
    stop_service(native.typesense.clone(), typesense::SERVICE).await;

    // Wait for Mailpit port to be released (OS may take time to free the port)
    port_check::wait_for_port_release(1025, std::time::Duration::from_secs(5)).await;

    // 4. Ensure PKI is ready (same certs for Traefik)
    let caddy_binary = crate::infra::paths::caddy_binary_path()?;
    if let Err(e) = caddy::pki::ensure_pki_ready(&caddy_binary) {
        error!("[Mode] PKI setup failed: {}", e);
        // Continue anyway - will fail with HTTPS but might work
    }

    // 5. Start Traefik
    info!("[Mode] Starting Traefik...");
    traefik::start_traefik(traefik_running, traefik_logs, traefik_log_process, emitter).await?;

    // 6. Emit event
    emitter.emit_serialized(events::MODE_CHANGED, &typed_events::ModeChanged);

    info!("[Mode] Successfully switched to Docker mode");
    Ok(())
}

/// Switches to Native mode.
///
/// 1. Stop Traefik container
/// 2. Start native services (Caddy, PHP-FPM, Datastore)
/// 3. Persist mode to database
/// 4. Emit mode:changed event
pub async fn switch_to_native(
    traefik_running: Arc<RwLock<bool>>,
    traefik_log_process: Arc<RwLock<Option<Child>>>,
    emitter: &EventEmitter,
    pool: &SqlitePool,
    start_native_services_fn: impl std::future::Future<Output = ()>,
) -> Result<()> {
    info!("[Mode] Switching to Native mode...");

    // 1. Persist mode early so background tasks see the correct mode
    update_dev_mode(pool, DevMode::Native).await?;

    // 2. Stop Traefik
    info!("[Mode] Stopping Traefik...");
    if let Err(e) = traefik::stop_traefik(traefik_running, traefik_log_process).await {
        error!("[Mode] Failed to stop Traefik: {}", e);
        // Continue anyway - ports might be free
    }

    // 3. Ensure PKI is ready
    let caddy_binary = crate::infra::paths::caddy_binary_path()?;
    if let Err(e) = caddy::pki::ensure_pki_ready(&caddy_binary) {
        error!("[Mode] PKI setup failed: {}", e);
    }

    // 4. Start native services
    info!("[Mode] Starting native services...");
    start_native_services_fn.await;

    // 5. Emit event
    emitter.emit_serialized(events::MODE_CHANGED, &typed_events::ModeChanged);

    info!("[Mode] Successfully switched to Native mode");
    Ok(())
}
