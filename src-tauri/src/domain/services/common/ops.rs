//! The `SingletonOps` trait defining all operations for a singleton service.

use super::config::SingletonConfig;
use super::types::{RunningSingleton, ServiceMetadata, StandardServiceState};
use crate::domain::services::ServiceId;
use crate::domain::settings::repository::get_dev_mode;
use crate::domain::settings::DevMode;
use crate::error::Result;
use sqlx::SqlitePool;
use std::collections::VecDeque;
use std::sync::Arc;
use tokio::sync::RwLock;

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
