//! Orchestration functions for singleton service lifecycle.

use super::config::SingletonConfig;
use super::ops::{SingletonHooks, SingletonIdentity, SingletonOps, SingletonRepository};
use super::types::{
    ServiceMetadata, ServiceRunStatus, ServiceStatusResponse, StandardServiceState,
};
use crate::domain::services::caddy;
use crate::domain::services::core::installable;
use crate::domain::services::core::process::stop_service;
use crate::domain::services::error::{Result, ServiceError};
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
        (Some(cfg), Some(meta)) => (Some(meta.latest.clone()), cfg.has_update(meta)),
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

    let config = ops.build_config(
        metadata.latest.clone(),
        metadata.sha256.clone(),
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
    // settled, the download pipeline no longer announces this.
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

/// Starts a shared service with pre-checks + post-start hook.
pub async fn start<S: SingletonRepository + SingletonHooks>(
    ops: &S,
    emitter: EventEmitter,
    pool: &SqlitePool,
    state: &StandardServiceState,
) -> Result<()> {
    let service = SingletonIdentity::service_id(ops);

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
///
/// Returns whether the port moved: a Container-mode pod can carry that port
/// in a pinned environment variable, which only the container's recreation
/// propagates (issue #138).
pub async fn update_config<S: SingletonOps>(
    ops: &S,
    pool: &SqlitePool,
    state: &StandardServiceState,
    caddy_running: &RwLock<Option<caddy::RunningCaddy>>,
    port: u16,
    auto_start: bool,
    emitter: EventEmitter,
) -> Result<bool> {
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

    Ok(port_changed)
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

    Ok(config
        .has_update(&metadata)
        .then(|| metadata.latest.clone()))
}

/// Updates a singleton service to the published version and archive.
pub async fn update_service<S: SingletonOps>(
    ops: &S,
    emitter: &EventEmitter,
    pool: &SqlitePool,
    state: &StandardServiceState,
) -> Result<ServiceStatusResponse<S::Config>> {
    update_service_with(
        ops,
        emitter,
        pool,
        state,
        ops.fetch_metadata(),
        async |metadata| {
            installable::download_and_install(ops, emitter, &metadata.latest, metadata).await
        },
    )
    .await
}

/// [`update_service`] with the published metadata and the installer injected.
pub(crate) async fn update_service_with<S: SingletonOps>(
    ops: &S,
    emitter: &EventEmitter,
    pool: &SqlitePool,
    state: &StandardServiceState,
    metadata: impl Future<Output = Result<ServiceMetadata>>,
    install: impl AsyncFnOnce(&ServiceMetadata) -> Result<()>,
) -> Result<ServiceStatusResponse<S::Config>> {
    let service = SingletonIdentity::service_id(ops);

    let Some(config) = ops.get_config(pool).await? else {
        return Err(ServiceError::NotFound(format!(
            "{} not installed",
            service.display_name()
        )));
    };

    // Metadata is resolved before anything is stopped: a failed read, or an
    // archive identical to the installed one, leaves a running service alone.
    let metadata = metadata.await?;
    *state.metadata.write().await = Some(metadata.clone());

    if !config.has_update(&metadata) {
        info!("[{}] Already up to date", service.display_name());
        return get_status(ops, pool, state).await;
    }

    emit_install_phase(emitter, service.as_str(), InstallPhase::Requested);

    let was_running = state.running.read().await.is_some();
    if was_running {
        ops.stop_process(state.running.clone()).await;
    }

    install(&metadata).await?;

    // Recorded only once the archive is installed, so a failure keeps the
    // previous version and checksum.
    let new_version = metadata.latest.clone();
    ops.update_package_db(pool, &new_version, &metadata.sha256)
        .await?;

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

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::super::config::StandardSingletonConfig;
    use super::super::ops::SingletonProcess;
    use super::super::types::RunningSingleton;
    use super::*;
    use crate::domain::services::core::ServiceId;

    /// A shared service whose only observable behaviors are whether it
    /// reports itself installed and whether its process was started.
    struct FakeSharedService {
        installed: bool,
        started: Arc<AtomicBool>,
    }

    impl FakeSharedService {
        fn new(installed: bool) -> Self {
            Self {
                installed,
                started: Arc::new(AtomicBool::new(false)),
            }
        }

        fn config(auto_start: bool) -> StandardSingletonConfig {
            StandardSingletonConfig {
                version: "1.0.0".into(),
                archive_sha256: "a".repeat(64),
                port: 8080,
                auto_start,
                installed_at: "2026-09-16T00:00:00Z".into(),
            }
        }
    }

    impl SingletonIdentity for FakeSharedService {
        type Config = StandardSingletonConfig;

        fn service_id(&self) -> ServiceId {
            ServiceId::Reverb
        }

        fn default_port(&self) -> u16 {
            8080
        }

        fn build_config(
            &self,
            version: String,
            archive_sha256: String,
            port: u16,
            auto_start: bool,
        ) -> Result<StandardSingletonConfig> {
            Ok(StandardSingletonConfig {
                version,
                archive_sha256,
                port,
                auto_start,
                installed_at: "2026-09-16T00:00:00Z".into(),
            })
        }
    }

    impl SingletonRepository for FakeSharedService {
        async fn is_installed(&self, _pool: &SqlitePool) -> Result<bool> {
            Ok(self.installed)
        }

        async fn get_config(&self, _pool: &SqlitePool) -> Result<Option<StandardSingletonConfig>> {
            Ok(Some(Self::config(true)))
        }

        async fn register(
            &self,
            _pool: &SqlitePool,
            _config: &StandardSingletonConfig,
        ) -> Result<()> {
            unimplemented!("the fake owns no row")
        }

        async fn unregister(&self, _pool: &SqlitePool) -> Result<()> {
            unimplemented!("the fake owns no row")
        }

        async fn update_config_db(
            &self,
            _pool: &SqlitePool,
            _port: u16,
            _auto_start: bool,
        ) -> Result<()> {
            unimplemented!("the fake owns no row")
        }

        async fn update_package_db(
            &self,
            _pool: &SqlitePool,
            _version: &str,
            _archive_sha256: &str,
        ) -> Result<()> {
            unimplemented!("the fake owns no row")
        }
    }

    impl SingletonProcess for FakeSharedService {
        async fn start_process(
            &self,
            _emitter: EventEmitter,
            _pool: &SqlitePool,
            _running: Arc<RwLock<Option<RunningSingleton>>>,
            _logs: Arc<parking_lot::RwLock<VecDeque<String>>>,
        ) -> Result<()> {
            self.started.store(true, Ordering::Relaxed);
            Ok(())
        }

        async fn stop_process(&self, _running: Arc<RwLock<Option<RunningSingleton>>>) {}
    }

    impl SingletonHooks for FakeSharedService {}

    async fn migrated_pool() -> SqlitePool {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::migrate!().run(&pool).await.unwrap();
        pool
    }

    fn silent_emitter() -> EventEmitter {
        Arc::new(|_: &str, _: serde_json::Value| {})
    }

    #[tokio::test]
    async fn a_start_reaches_its_install_check_whatever_the_projects_run_in() {
        let pool = migrated_pool().await;
        let ops = FakeSharedService::new(false);
        let state = StandardServiceState::default();

        let failure = start(&ops, silent_emitter(), &pool, &state).await;

        // The gesture runs its own checks and no mode's: a shared service
        // is pilotable whatever the projects run in (ADR 0025).
        assert!(
            matches!(failure, Err(ServiceError::NotFound(_))),
            "the start must reach the install check, not a mode refusal: {failure:?}"
        );
    }

    #[tokio::test]
    async fn an_installed_service_auto_starts_whatever_the_projects_run_in() {
        let pool = migrated_pool().await;
        let ops = FakeSharedService::new(true);
        let state = StandardServiceState::default();

        ops.handle_auto_start(
            &silent_emitter(),
            &pool,
            &FakeSharedService::config(true),
            &state,
        )
        .await
        .unwrap();

        assert!(
            ops.started.load(Ordering::Relaxed),
            "an installed shared service with auto_start runs in either mode"
        );
    }
}
