//! Shared types, traits, and orchestration for singleton services (Reverb, Garage, Typesense).

use super::caddy;
use super::process::{stop_service, ManagedProcess};
use super::ServiceId;
use crate::domain::settings::repository::get_dev_mode;
use crate::domain::settings::DevMode;
use crate::error::{AppError, Result};
use crate::infrastructure::{
    archive_extension_from_filename, create_download_client, download_with_progress,
    extract_archive, verify_sha256, BINARIES_BASE_URL, DOWNLOAD_TIMEOUT,
};
use log::info;
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::Arc;
use tokio::sync::RwLock;

/// Run status for installable singleton services.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum ServiceRunStatus {
    NotInstalled,
    Stopped,
    Running,
}

/// Generic status response for installable singleton services.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceStatusResponse<C: Serialize> {
    pub status: ServiceRunStatus,
    pub startup_error: Option<serde_json::Value>,
    pub config: Option<C>,
    pub latest_version: Option<String>,
    pub update_available: bool,
}

/// Metadata from the update server for a singleton service binary.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServiceMetadata {
    pub latest: String,
    pub sha256: String,
    pub filename: String,
}

/// A running singleton service process (child + pid + port).
pub struct RunningSingleton {
    pub child: Child,
    pub pid: u32,
    pub port: u16,
}

impl ManagedProcess for RunningSingleton {
    fn child_mut(&mut self) -> &mut Child {
        &mut self.child
    }
    fn pid(&self) -> u32 {
        self.pid
    }
}

pub const MAX_LOG_LINES: usize = 100;

/// Groups related state for a singleton service.
pub struct SingletonServiceState<R, M> {
    pub running: Arc<RwLock<Option<R>>>,
    pub startup_error: Arc<RwLock<Option<serde_json::Value>>>,
    pub logs: Arc<parking_lot::RwLock<VecDeque<String>>>,
    pub metadata: Arc<RwLock<Option<M>>>,
}

impl<R, M> SingletonServiceState<R, M> {
    pub fn new() -> Self {
        Self {
            running: Arc::new(RwLock::new(None)),
            startup_error: Arc::new(RwLock::new(None)),
            logs: Arc::new(parking_lot::RwLock::new(VecDeque::with_capacity(
                MAX_LOG_LINES,
            ))),
            metadata: Arc::new(RwLock::new(None)),
        }
    }
}

impl<R, M> Clone for SingletonServiceState<R, M> {
    fn clone(&self) -> Self {
        Self {
            running: self.running.clone(),
            startup_error: self.startup_error.clone(),
            logs: self.logs.clone(),
            metadata: self.metadata.clone(),
        }
    }
}

impl<R, M> Default for SingletonServiceState<R, M> {
    fn default() -> Self {
        Self::new()
    }
}

pub type StandardServiceState = SingletonServiceState<RunningSingleton, ServiceMetadata>;

/// Common accessors for singleton service configurations.
pub trait SingletonConfig: Clone + Serialize + Send + Sync {
    fn version(&self) -> &str;
    fn port(&self) -> u16;
    fn auto_start(&self) -> bool;
}

/// Standard configuration for singleton services with the 4-column schema
/// (version, port, auto_start, installed_at). Used by Reverb and Typesense.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StandardSingletonConfig {
    pub version: String,
    pub port: u16,
    pub auto_start: bool,
    pub installed_at: String,
}

impl SingletonConfig for StandardSingletonConfig {
    fn version(&self) -> &str {
        &self.version
    }
    fn port(&self) -> u16 {
        self.port
    }
    fn auto_start(&self) -> bool {
        self.auto_start
    }
}

/// Defines all operations for a singleton service (identity, repository, download, process, hooks).
///
/// Implemented by zero-sized structs (e.g. `ReverbOps`, `TypesenseOps`, `GarageOps`)
/// that delegate to existing repository/download/manager free functions.
pub trait SingletonOps: Send + Sync {
    type Config: SingletonConfig;

    // -- Identity --
    fn service_id(&self) -> ServiceId;
    fn default_port(&self) -> u16;

    // -- Config --
    fn normalize_version(&self, raw: &str) -> String {
        raw.to_string()
    }
    fn build_config(&self, version: String, port: u16, auto_start: bool) -> Result<Self::Config>;

    // -- Repository --
    async fn is_installed(&self, pool: &SqlitePool) -> Result<bool>;
    async fn get_config(&self, pool: &SqlitePool) -> Result<Option<Self::Config>>;
    async fn register(&self, pool: &SqlitePool, config: &Self::Config) -> Result<()>;
    async fn unregister(&self, pool: &SqlitePool) -> Result<()>;
    async fn update_config_db(&self, pool: &SqlitePool, port: u16, auto_start: bool) -> Result<()>;
    async fn update_version_db(&self, pool: &SqlitePool, version: &str) -> Result<()>;

    // -- Download --
    async fn fetch_metadata(&self) -> Result<ServiceMetadata>;
    async fn download_and_extract(
        &self,
        app: &tauri::AppHandle,
        meta: &ServiceMetadata,
    ) -> Result<()>;
    async fn remove_installation(&self) -> Result<()>;

    // -- Process --
    async fn start_process(
        &self,
        app: tauri::AppHandle,
        pool: &SqlitePool,
        running: Arc<RwLock<Option<RunningSingleton>>>,
        logs: Arc<parking_lot::RwLock<VecDeque<String>>>,
    ) -> Result<()>;
    async fn stop_process(&self, running: Arc<RwLock<Option<RunningSingleton>>>);

    // -- Hooks (defaults provided) --

    /// Called after installation when auto_start is true.
    /// Default: start the service (skip in Docker mode).
    /// Garage overrides this to also initialize the cluster.
    async fn handle_auto_start(
        &self,
        app: &tauri::AppHandle,
        pool: &SqlitePool,
        config: &Self::Config,
        state: &StandardServiceState,
    ) -> Result<()> {
        if !config.auto_start() {
            return Ok(());
        }

        let mode = get_dev_mode(pool).await.unwrap_or(DevMode::Docker);
        if mode == DevMode::Docker {
            return Ok(());
        }

        if let Err(e) = self
            .start_process(app.clone(), pool, state.running.clone(), state.logs.clone())
            .await
        {
            log::warn!(
                "[{}] Auto-start after installation failed: {}",
                self.service_id().display_name(),
                e
            );
        }
        Ok(())
    }

    /// Called after a successful start. Default: no-op.
    /// Garage overrides this to initialize the cluster if not yet done.
    async fn post_start(
        &self,
        _pool: &SqlitePool,
        _config: &Self::Config,
        _state: &StandardServiceState,
    ) -> Result<()> {
        Ok(())
    }

    /// Called when the port changes in update_config. Default: no-op.
    /// Garage overrides this to regenerate garage.toml.
    async fn on_port_changed(&self, _new_port: u16, _config: &Self::Config) -> Result<()> {
        Ok(())
    }
}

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
            let normalized = ops.normalize_version(&meta.latest);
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
    app: &tauri::AppHandle,
    pool: &SqlitePool,
    state: &StandardServiceState,
    caddy_running: &RwLock<Option<super::caddy::RunningCaddy>>,
    port: Option<u16>,
    auto_start: Option<bool>,
) -> Result<ServiceStatusResponse<S::Config>> {
    let service = ops.service_id();

    if ops.is_installed(pool).await? {
        return Err(AppError::InvalidInput(format!(
            "{} is already installed",
            service.display_name()
        )));
    }

    let metadata = ops.fetch_metadata().await?;
    ops.download_and_extract(app, &metadata).await?;

    let version = ops.normalize_version(&metadata.latest);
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

    ops.handle_auto_start(app, pool, &config, state).await?;

    get_status(ops, pool, state).await
}

/// Removes a singleton service: stop, unregister, remove files, regenerate Caddy.
pub async fn remove<S: SingletonOps>(
    ops: &S,
    state: &StandardServiceState,
    caddy_running: &RwLock<Option<super::caddy::RunningCaddy>>,
    pool: &SqlitePool,
) -> Result<()> {
    let service = ops.service_id();

    if state.running.read().await.is_some() {
        stop_service(state.running.clone(), service).await;
    }

    ops.unregister(pool).await?;
    ops.remove_installation().await?;

    info!("[{}] Removed", service.display_name());

    caddy::regenerate_and_reload(pool, caddy_running).await?;

    Ok(())
}

/// Starts a singleton service with pre-checks + post-start hook.
pub async fn start<S: SingletonOps>(
    ops: &S,
    app: tauri::AppHandle,
    pool: &SqlitePool,
    state: &StandardServiceState,
) -> Result<()> {
    let service = ops.service_id();

    let mode = get_dev_mode(pool).await?;
    if mode == DevMode::Docker {
        return Err(AppError::ServiceInitFailed(format!(
            "{} is not available in Docker mode. Each project manages its own {} via docker-compose.",
            service.display_name(),
            service.display_name().to_lowercase()
        )));
    }

    if !ops.is_installed(pool).await? {
        return Err(AppError::ServiceNotFound(format!(
            "{} not installed",
            service.display_name()
        )));
    }

    *state.startup_error.write().await = None;

    let config = ops.get_config(pool).await?.ok_or_else(|| {
        AppError::ServiceNotFound(format!("{} config not found", service.display_name()))
    })?;

    ops.start_process(app, pool, state.running.clone(), state.logs.clone())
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
    caddy_running: &RwLock<Option<super::caddy::RunningCaddy>>,
    port: u16,
    auto_start: bool,
    app: tauri::AppHandle,
) -> Result<()> {
    let service = ops.service_id();

    if !ops.is_installed(pool).await? {
        return Err(AppError::ServiceNotFound(format!(
            "{} not installed",
            service.display_name()
        )));
    }

    let current_config = ops.get_config(pool).await?.ok_or_else(|| {
        AppError::ServiceNotFound(format!("{} config not found", service.display_name()))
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
        ops.start_process(app, pool, state.running.clone(), state.logs.clone())
            .await?;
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

    let normalized = ops.normalize_version(&metadata.latest);
    if config.version() != normalized {
        Ok(Some(normalized))
    } else {
        Ok(None)
    }
}

/// Updates a singleton service to the latest version.
pub async fn update_service<S: SingletonOps>(
    ops: &S,
    app: &tauri::AppHandle,
    pool: &SqlitePool,
    state: &StandardServiceState,
) -> Result<ServiceStatusResponse<S::Config>> {
    let service = ops.service_id();

    if !ops.is_installed(pool).await? {
        return Err(AppError::ServiceNotFound(format!(
            "{} not installed",
            service.display_name()
        )));
    }

    let was_running = state.running.read().await.is_some();
    if was_running {
        ops.stop_process(state.running.clone()).await;
    }

    let metadata = ops.fetch_metadata().await?;
    ops.download_and_extract(app, &metadata).await?;

    let new_version = ops.normalize_version(&metadata.latest);
    ops.update_version_db(pool, &new_version).await?;

    *state.metadata.write().await = Some(metadata);

    info!(
        "[{}] Updated to version {}",
        service.display_name(),
        new_version
    );

    if was_running {
        if let Err(e) = ops
            .start_process(app.clone(), pool, state.running.clone(), state.logs.clone())
            .await
        {
            log::warn!(
                "[{}] Failed to restart after update: {}",
                service.display_name(),
                e
            );
            *state.startup_error.write().await = serde_json::to_value(&e).ok();
        }
    }

    get_status(ops, pool, state).await
}

/// Generates the 7 standard Tauri commands for a singleton service:
/// `get_{service}_status`, `install_{service}`, `remove_{service}`, `start_{service}`,
/// `update_{service}_config`, `check_{service}_update`, `update_{service}`.
///
/// The caller must have `common`, `State`, `AppState`, and `Result` in scope.
#[macro_export]
macro_rules! singleton_commands {
    ($service:ident, $state_field:ident, $Ops:ident, $StatusResponse:ty) => {
        paste::paste! {
            #[tauri::command]
            pub async fn [<get_ $service _status>](
                state: State<'_, AppState>,
            ) -> Result<$StatusResponse> {
                common::get_status(&$Ops, &state.db, &state.$state_field).await
            }

            #[tauri::command]
            pub async fn [<install_ $service>](
                state: State<'_, AppState>,
                app: tauri::AppHandle,
                port: Option<u16>,
                auto_start: Option<bool>,
            ) -> Result<$StatusResponse> {
                common::install(
                    &$Ops,
                    &app,
                    &state.db,
                    &state.$state_field,
                    &state.caddy.running,
                    port,
                    auto_start,
                )
                .await
            }

            #[tauri::command]
            pub async fn [<remove_ $service>](state: State<'_, AppState>) -> Result<()> {
                common::remove(&$Ops, &state.$state_field, &state.caddy.running, &state.db).await
            }

            #[tauri::command]
            pub async fn [<start_ $service>](
                state: State<'_, AppState>,
                app: tauri::AppHandle,
            ) -> Result<()> {
                common::start(&$Ops, app, &state.db, &state.$state_field).await
            }

            #[tauri::command]
            pub async fn [<update_ $service _config>](
                state: State<'_, AppState>,
                app: tauri::AppHandle,
                port: u16,
                auto_start: bool,
            ) -> Result<()> {
                common::update_config(
                    &$Ops,
                    &state.db,
                    &state.$state_field,
                    &state.caddy.running,
                    port,
                    auto_start,
                    app,
                )
                .await
            }

            #[tauri::command]
            pub async fn [<check_ $service _update>](
                state: State<'_, AppState>,
            ) -> Result<Option<String>> {
                common::check_update(&$Ops, &state.db, &state.$state_field).await
            }

            #[tauri::command]
            pub async fn [<update_ $service>](
                state: State<'_, AppState>,
                app: tauri::AppHandle,
            ) -> Result<$StatusResponse> {
                common::update_service(&$Ops, &app, &state.db, &state.$state_field).await
            }
        }
    };
}

/// Generates trivial Tauri commands for singleton services:
/// `stop_$service`, `get_${service}_logs`, `clear_${service}_logs`, `refresh_${service}_metadata`.
///
/// The caller must have `super::manager`, `super::download`, `common`, `State`, and `AppState` in scope.
#[macro_export]
macro_rules! singleton_trivial_commands {
    ($service:ident, $state_field:ident) => {
        paste::paste! {
            #[tauri::command]
            pub async fn [<stop_ $service>](state: State<'_, AppState>) -> Result<()> {
                manager::[<stop_ $service _internal>](state.$state_field.running.clone()).await;
                Ok(())
            }

            #[tauri::command]
            pub fn [<get_ $service _logs>](state: State<'_, AppState>) -> Vec<String> {
                common::get_logs(&state.$state_field.logs)
            }

            #[tauri::command]
            pub fn [<clear_ $service _logs>](state: State<'_, AppState>) {
                common::clear_logs(&state.$state_field.logs);
            }

            #[tauri::command]
            pub async fn [<refresh_ $service _metadata>](state: State<'_, AppState>) -> Result<()> {
                common::refresh_singleton_metadata(&state.$state_field.metadata, download::fetch_metadata()).await
            }
        }
    };
}

/// Implements `SingletonOps` for singleton services.
///
/// Two forms:
/// - **Simple** (Reverb, Typesense): generates all methods via delegation.
/// - **With hooks** (Garage): same delegation, plus custom overrides for
///   `handle_auto_start`, `post_start`, and/or `on_port_changed`.
///
/// The caller must have `super::{repository, download, manager}` and the config type in scope.
#[macro_export]
macro_rules! singleton_ops_impl {
    // Internal rule: shared method implementations
    (@methods $Ops:ident, $Config:ty, $service_id:expr, $default_port:expr,
     build_config: |$v:ident, $p:ident, $a:ident| $build:expr,
     start_fn: $start:path, stop_fn: $stop:path
    ) => {
        type Config = $Config;

        fn service_id(&self) -> $crate::domain::services::ServiceId {
            $service_id
        }

        fn default_port(&self) -> u16 {
            $default_port
        }

        fn build_config(
            &self,
            $v: String,
            $p: u16,
            $a: bool,
        ) -> $crate::error::Result<$Config> {
            $build
        }

        async fn is_installed(&self, pool: &sqlx::SqlitePool) -> $crate::error::Result<bool> {
            repository::is_installed(pool).await
        }

        async fn get_config(
            &self,
            pool: &sqlx::SqlitePool,
        ) -> $crate::error::Result<Option<$Config>> {
            repository::get_config(pool).await
        }

        async fn register(
            &self,
            pool: &sqlx::SqlitePool,
            config: &$Config,
        ) -> $crate::error::Result<()> {
            repository::register(pool, config).await
        }

        async fn unregister(&self, pool: &sqlx::SqlitePool) -> $crate::error::Result<()> {
            repository::unregister(pool).await
        }

        async fn update_config_db(
            &self,
            pool: &sqlx::SqlitePool,
            port: u16,
            auto_start: bool,
        ) -> $crate::error::Result<()> {
            repository::update_config(pool, port, auto_start).await
        }

        async fn update_version_db(
            &self,
            pool: &sqlx::SqlitePool,
            version: &str,
        ) -> $crate::error::Result<()> {
            repository::update_version(pool, version).await
        }

        async fn fetch_metadata(
            &self,
        ) -> $crate::error::Result<$crate::domain::services::common::ServiceMetadata> {
            download::fetch_metadata().await
        }

        async fn download_and_extract(
            &self,
            app: &tauri::AppHandle,
            meta: &$crate::domain::services::common::ServiceMetadata,
        ) -> $crate::error::Result<()> {
            download::download_and_extract(app, meta).await
        }

        async fn remove_installation(&self) -> $crate::error::Result<()> {
            download::remove_installation().await
        }

        async fn start_process(
            &self,
            app: tauri::AppHandle,
            pool: &sqlx::SqlitePool,
            running: std::sync::Arc<
                tokio::sync::RwLock<Option<$crate::domain::services::common::RunningSingleton>>,
            >,
            logs: std::sync::Arc<parking_lot::RwLock<std::collections::VecDeque<String>>>,
        ) -> $crate::error::Result<()> {
            $start(app, pool, running, logs).await
        }

        async fn stop_process(
            &self,
            running: std::sync::Arc<
                tokio::sync::RwLock<Option<$crate::domain::services::common::RunningSingleton>>,
            >,
        ) {
            $stop(running).await;
        }
    };

    // Simple form (no hooks) — Reverb, Typesense
    (
        $Ops:ident, $Config:ty, $service_id:expr, $default_port:expr,
        build_config: |$v:ident, $p:ident, $a:ident| $build:expr,
        start_fn: $start:path,
        stop_fn: $stop:path
    ) => {
        impl $crate::domain::services::common::SingletonOps for $Ops {
            $crate::singleton_ops_impl!(@methods $Ops, $Config, $service_id, $default_port,
                build_config: |$v, $p, $a| $build,
                start_fn: $start, stop_fn: $stop
            );
        }
    };

    // Hooks form — Garage (custom handle_auto_start, post_start, on_port_changed)
    (
        $Ops:ident, $Config:ty, $service_id:expr, $default_port:expr,
        build_config: |$v:ident, $p:ident, $a:ident| $build:expr,
        start_fn: $start:path,
        stop_fn: $stop:path,
        hooks: { $($hook:item)* }
    ) => {
        impl $crate::domain::services::common::SingletonOps for $Ops {
            $crate::singleton_ops_impl!(@methods $Ops, $Config, $service_id, $default_port,
                build_config: |$v, $p, $a| $build,
                start_fn: $start, stop_fn: $stop
            );

            $($hook)*
        }
    };
}

pub fn get_logs(buffer: &parking_lot::RwLock<VecDeque<String>>) -> Vec<String> {
    buffer.read().iter().cloned().collect()
}

pub fn clear_logs(buffer: &parking_lot::RwLock<VecDeque<String>>) {
    buffer.write().clear();
}

/// Refreshes metadata from the update server.
pub async fn refresh_singleton_metadata(
    metadata_lock: &RwLock<Option<ServiceMetadata>>,
    fetch_metadata: impl std::future::Future<Output = Result<ServiceMetadata>>,
) -> Result<()> {
    let metadata = fetch_metadata.await?;
    *metadata_lock.write().await = Some(metadata);
    Ok(())
}

/// Downloads and extracts a singleton service binary archive.
pub async fn download_singleton_binary(
    app: &tauri::AppHandle,
    metadata: &ServiceMetadata,
    service: ServiceId,
    install_dir: &Path,
) -> Result<()> {
    let parent_dir = install_dir.parent().ok_or_else(|| {
        AppError::Path(format!(
            "{}: install path has no parent",
            service.display_name()
        ))
    })?;

    info!(
        "[{}] Installing to {}",
        service.display_name(),
        install_dir.display()
    );
    tokio::fs::create_dir_all(parent_dir).await?;

    let download_url = format!("{}/{}", BINARIES_BASE_URL, metadata.filename);
    info!(
        "[{}] Downloading from {}",
        service.display_name(),
        download_url
    );

    let extension = archive_extension_from_filename(&metadata.filename);
    let temp_archive = parent_dir.join(format!("{}-downloading.{}", service.as_str(), extension));
    let download_event = format!("{}:download_progress", service.as_str());

    let client = create_download_client(DOWNLOAD_TIMEOUT)?;
    download_with_progress(
        app,
        &client,
        &download_url,
        &temp_archive,
        &download_event,
        Some(&metadata.latest),
    )
    .await?;

    verify_sha256(&temp_archive, &metadata.sha256).await?;

    info!(
        "[{}] Download complete, extracting...",
        service.display_name()
    );

    let archive = temp_archive.clone();
    let dest = parent_dir.to_path_buf();
    let dir_name = service.as_str().to_string();
    tokio::task::spawn_blocking(move || extract_archive(&archive, &dest, &dir_name, false))
        .await
        .map_err(|e| AppError::Download(format!("Task join error: {}", e)))??;

    let _ = tokio::fs::remove_file(&temp_archive).await;

    info!("[{}] Installation complete", service.display_name());
    Ok(())
}

/// Removes multiple directories if they exist.
pub async fn remove_dirs(dirs: &[PathBuf]) -> Result<()> {
    for dir in dirs {
        if tokio::fs::try_exists(dir).await.unwrap_or(false) {
            tokio::fs::remove_dir_all(dir).await?;
        }
    }
    Ok(())
}

/// Generates `fetch_metadata`, `download_and_extract`, and `remove_installation` for singleton
/// service download modules.
///
/// Two forms:
/// - **`platform_specific`** (Garage, Typesense): metadata URL includes platform and arch.
/// - **`custom`** (Reverb): caller provides its own `fetch_metadata`; macro only generates
///   `download_and_extract` and `remove_installation`.
#[macro_export]
macro_rules! singleton_download {
    // Platform-specific metadata URL (Garage, Typesense)
    (platform_specific {
        service: $service_id:expr,
        install_dir: $install_dir:expr,
        verify_path: $verify_path:expr,
        verify_desc: $verify_desc:expr,
        executable: $executable:expr,
        remove_dirs: [$($dir:expr),+ $(,)?] $(,)?
    }) => {
        pub async fn fetch_metadata() -> $crate::error::Result<$crate::domain::services::common::ServiceMetadata> {
            let platform = $crate::infrastructure::paths::platform_name();
            let arch = $crate::infrastructure::paths::arch_name();
            let url = format!(
                "{}/metadata-{}-{}-{}.json",
                $crate::infrastructure::BINARIES_BASE_URL,
                $service_id.as_str(),
                platform,
                arch
            );
            log::debug!("[{}] Fetching metadata from {}", $service_id.display_name(), url);
            $crate::infrastructure::fetch_json(&url, 300).await
        }

        $crate::singleton_download!(@shared
            service: $service_id,
            install_dir: $install_dir,
            verify_path: $verify_path,
            verify_desc: $verify_desc,
            executable: $executable,
            remove_dirs: [$($dir),+]
        );
    };

    // Custom fetch_metadata provided by caller; macro generates download + remove only
    (custom {
        service: $service_id:expr,
        install_dir: $install_dir:expr,
        verify_path: $verify_path:expr,
        verify_desc: $verify_desc:expr,
        executable: $executable:expr,
        remove_dirs: [$($dir:expr),+ $(,)?] $(,)?
    }) => {
        $crate::singleton_download!(@shared
            service: $service_id,
            install_dir: $install_dir,
            verify_path: $verify_path,
            verify_desc: $verify_desc,
            executable: $executable,
            remove_dirs: [$($dir),+]
        );
    };

    // Internal: shared download_and_extract + remove_installation
    (@shared
        service: $service_id:expr,
        install_dir: $install_dir:expr,
        verify_path: $verify_path:expr,
        verify_desc: $verify_desc:expr,
        executable: $executable:expr,
        remove_dirs: [$($dir:expr),+]
    ) => {
        pub async fn download_and_extract(
            app: &tauri::AppHandle,
            metadata: &$crate::domain::services::common::ServiceMetadata,
        ) -> $crate::error::Result<()> {
            let install_dir = $install_dir;
            $crate::domain::services::common::download_singleton_binary(
                app, metadata, $service_id, &install_dir,
            )
            .await?;

            let verify_path = $verify_path;
            if !verify_path.exists() {
                return Err($crate::error::AppError::Download(format!(
                    "Extraction failed: {} not found at {}",
                    $verify_desc,
                    verify_path.display()
                )));
            }

            if $executable {
                $crate::infrastructure::set_executable(&verify_path)?;
            }

            Ok(())
        }

        pub async fn remove_installation() -> $crate::error::Result<()> {
            $crate::domain::services::common::remove_dirs(&[$($dir),+]).await
        }
    };
}
