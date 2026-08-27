//! Orchestration functions for singleton service lifecycle.

use super::config::SingletonConfig;
use super::ops::{SingletonIdentity, SingletonOps};
use super::types::{ServiceRunStatus, ServiceStatusResponse, StandardServiceState};
use crate::domain::services::caddy;
use crate::domain::services::core::installable;
use crate::domain::services::core::process::stop_service;
use crate::domain::services::error::{Result, ServiceError};
use crate::domain::settings::DevMode;
use crate::domain::settings::repository::get_dev_mode;
use crate::shared::event_emitter::EventEmitter;
use crate::shared::events::{
    InstallPhase, emit_install_complete, emit_install_phase, emit_update_complete,
};
use log::info;
use sqlx::SqlitePool;
use tokio::sync::RwLock;

/// Returns the current status of a singleton service.
pub async fn get_status<S: SingletonOps>(
    ops: &S,
    pool: &SqlitePool,
    state: &StandardServiceState,
) -> Result<ServiceStatusResponse<S::Config>> {
    let config = ops.get_config(pool).await?;
    let is_running = state.running.read().await.is_some();
    let startup_error = state.startup_error.read().await.clone();
    let metadata = state.metadata.read().await.clone();

    let status = match (&config, is_running) {
        (None, _) => ServiceRunStatus::NotInstalled,
        (Some(_), true) => ServiceRunStatus::Running,
        (Some(_), false) => ServiceRunStatus::Stopped,
    };

    let (latest_version, update_available) = match (&config, &metadata) {
        (Some(cfg), Some(meta)) => {
            let normalized = meta.latest.clone();
            let update = cfg.version() != normalized;
            (Some(normalized), update)
        }
        _ => (None, false),
    };

    Ok(ServiceStatusResponse {
        status,
        startup_error,
        config,
        latest_version,
        update_available,
    })
}

/// Installs a singleton service: download, register, regenerate Caddy, auto-start.
pub async fn install<S: SingletonOps>(
    ops: &S,
    emitter: &EventEmitter,
    pool: &SqlitePool,
    state: &StandardServiceState,
    caddy_running: &RwLock<Option<caddy::RunningCaddy>>,
    port: Option<u16>,
    auto_start: Option<bool>,
) -> Result<ServiceStatusResponse<S::Config>> {
    let service = SingletonIdentity::service_id(ops);

    if ops.is_installed(pool).await? {
        return Err(ServiceError::InvalidInput(format!(
            "{} is already installed",
            service.display_name()
        )));
    }

    emit_install_phase(emitter, service.as_str(), InstallPhase::Requested);

    let metadata = ops.fetch_metadata().await?;
    installable::download_and_install(ops, emitter, &metadata.latest.clone(), &metadata).await?;

    let version = metadata.latest.clone();
    let config = ops.build_config(
        version,
        port.unwrap_or(ops.default_port()),
        auto_start.unwrap_or(true),
    )?;
    ops.register(pool, &config).await?;

    *state.metadata.write().await = Some(metadata);

    info!(
        "[{}] Installed version {}",
        service.display_name(),
        config.version()
    );

    caddy::regenerate_and_reload(pool, caddy_running).await?;

    ops.handle_auto_start(emitter, pool, &config, state).await?;

    // Emit completion only after registration, Caddy reload, and auto-start have
    // settled — the download pipeline no longer announces this.
    emit_install_complete(emitter, service.as_str());

    get_status(ops, pool, state).await
}

/// Removes a singleton service: stop, unregister, remove files, regenerate Caddy.
pub async fn remove<S: SingletonOps>(
    ops: &S,
    state: &StandardServiceState,
    caddy_running: &RwLock<Option<caddy::RunningCaddy>>,
    pool: &SqlitePool,
) -> Result<()> {
    let service = SingletonIdentity::service_id(ops);

    if state.running.read().await.is_some() {
        stop_service(state.running.clone(), service).await;
    }

    ops.unregister(pool).await?;
    ops.remove_installation().await?;

    info!("[{}] Removed", service.display_name());

    caddy::regenerate_and_reload(pool, caddy_running).await?;

    Ok(())
}

/// The refusal shared by the singleton start guard and the Container-mode
/// creation validation: these services have no per-project container Unit
/// yet, so a Container-mode selection cannot be honored.
pub fn container_mode_refusal(service: crate::domain::services::core::ServiceId) -> ServiceError {
    ServiceError::InitFailed(format!(
        "{} is not available in Container mode; {} in containers comes with the per-project Units.",
        service.display_name(),
        service.display_name().to_lowercase()
    ))
}

/// Starts a singleton service with pre-checks + post-start hook.
pub async fn start<S: SingletonOps>(
    ops: &S,
    emitter: EventEmitter,
    pool: &SqlitePool,
    state: &StandardServiceState,
) -> Result<()> {
    let service = SingletonIdentity::service_id(ops);

    let mode = get_dev_mode(pool).await?;
    if mode == DevMode::Container {
        return Err(container_mode_refusal(service));
    }

    if !ops.is_installed(pool).await? {
        return Err(ServiceError::NotFound(format!(
            "{} not installed",
            service.display_name()
        )));
    }

    *state.startup_error.write().await = None;

    let config = ops.get_config(pool).await?.ok_or_else(|| {
        ServiceError::NotFound(format!("{} config not found", service.display_name()))
    })?;

    ops.start_process(emitter, pool, state.running.clone(), state.logs.clone())
        .await?;

    ops.post_start(pool, &config, state).await?;

    Ok(())
}

/// Updates a singleton service's config (port + auto_start), regenerates Caddy,
/// and restarts if the port changed while running.
pub async fn update_config<S: SingletonOps>(
    ops: &S,
    pool: &SqlitePool,
    state: &StandardServiceState,
    caddy_running: &RwLock<Option<caddy::RunningCaddy>>,
    port: u16,
    auto_start: bool,
    emitter: EventEmitter,
) -> Result<()> {
    let service = SingletonIdentity::service_id(ops);

    if !ops.is_installed(pool).await? {
        return Err(ServiceError::NotFound(format!(
            "{} not installed",
            service.display_name()
        )));
    }

    let current_config = ops.get_config(pool).await?.ok_or_else(|| {
        ServiceError::NotFound(format!("{} config not found", service.display_name()))
    })?;

    let port_changed = current_config.port() != port;

    ops.update_config_db(pool, port, auto_start).await?;

    if port_changed {
        ops.on_port_changed(port, &current_config).await?;
    }

    caddy::regenerate_and_reload(pool, caddy_running).await?;

    if port_changed && state.running.read().await.is_some() {
        info!(
            "[{}] Port changed, restarting with new port {}",
            service.display_name(),
            port
        );
        ops.stop_process(state.running.clone()).await;
        // Reuse the canonical start path so the restart also clears startup_error
        // and runs the post_start hook, instead of a divergent partial restart.
        start(ops, emitter, pool, state).await?;
    }

    Ok(())
}

/// Checks for updates to a singleton service binary.
/// Returns `Some(new_version)` if an update is available, `None` otherwise.
pub async fn check_update<S: SingletonOps>(
    ops: &S,
    pool: &SqlitePool,
    state: &StandardServiceState,
) -> Result<Option<String>> {
    let Some(config) = ops.get_config(pool).await? else {
        return Ok(None);
    };

    let metadata = ops.fetch_metadata().await?;
    *state.metadata.write().await = Some(metadata.clone());

    let normalized = metadata.latest.clone();
    if config.version() != normalized {
        Ok(Some(normalized))
    } else {
        Ok(None)
    }
}

/// Updates a singleton service to the latest version.
pub async fn update_service<S: SingletonOps>(
    ops: &S,
    emitter: &EventEmitter,
    pool: &SqlitePool,
    state: &StandardServiceState,
) -> Result<ServiceStatusResponse<S::Config>> {
    let service = SingletonIdentity::service_id(ops);

    if !ops.is_installed(pool).await? {
        return Err(ServiceError::NotFound(format!(
            "{} not installed",
            service.display_name()
        )));
    }

    emit_install_phase(emitter, service.as_str(), InstallPhase::Requested);

    let was_running = state.running.read().await.is_some();
    if was_running {
        ops.stop_process(state.running.clone()).await;
    }

    let metadata = ops.fetch_metadata().await?;
    installable::download_and_install(ops, emitter, &metadata.latest.clone(), &metadata).await?;

    let new_version = metadata.latest.clone();
    ops.update_version_db(pool, &new_version).await?;

    *state.metadata.write().await = Some(metadata);

    info!(
        "[{}] Updated to version {}",
        service.display_name(),
        new_version
    );

    if was_running
        && let Err(e) = ops
            .start_process(
                emitter.clone(),
                pool,
                state.running.clone(),
                state.logs.clone(),
            )
            .await
    {
        log::warn!(
            "[{}] Failed to restart after update: {}",
            service.display_name(),
            e
        );
        let app_error: crate::error::AppError = e.into();
        *state.startup_error.write().await = serde_json::to_value(&app_error).ok();
    }

    emit_update_complete(emitter, service.as_str());

    get_status(ops, pool, state).await
}
