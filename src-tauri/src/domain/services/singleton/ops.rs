//! Sub-traits for singleton service operations, split by responsibility (SRP/ISP).

use super::config::SingletonConfig;
use super::types::{RunningSingleton, ServiceMetadata, StandardServiceState};
use crate::domain::services::core::ServiceId;
use crate::domain::services::core::installable::Installable;
use crate::domain::services::error::Result;
use crate::domain::settings::DevMode;
use crate::domain::settings::repository::get_dev_mode;
use crate::shared::event_emitter::EventEmitter;
use sqlx::SqlitePool;
use std::collections::VecDeque;
use std::sync::Arc;
use tokio::sync::RwLock;

/// Identity and config construction for a singleton service.
pub trait SingletonIdentity: Send + Sync {
    type Config: SingletonConfig;

    fn service_id(&self) -> ServiceId;
    fn default_port(&self) -> u16;

    fn normalize_version(&self, raw: &str) -> String {
        raw.to_string()
    }

    fn build_config(&self, version: String, port: u16, auto_start: bool) -> Result<Self::Config>;
}

/// Database persistence for a singleton service.
pub trait SingletonRepository: SingletonIdentity {
    async fn is_installed(&self, pool: &SqlitePool) -> Result<bool>;
    async fn get_config(&self, pool: &SqlitePool) -> Result<Option<Self::Config>>;
    async fn register(&self, pool: &SqlitePool, config: &Self::Config) -> Result<()>;
    async fn unregister(&self, pool: &SqlitePool) -> Result<()>;
    async fn update_config_db(&self, pool: &SqlitePool, port: u16, auto_start: bool) -> Result<()>;
    async fn update_version_db(&self, pool: &SqlitePool, version: &str) -> Result<()>;
}

/// Binary management for a singleton service (metadata fetch + removal).
///
/// Download mechanics are handled by [`Installable`].
pub trait SingletonBinaryOps: SingletonIdentity {
    async fn fetch_metadata(&self) -> Result<ServiceMetadata>;
    async fn remove_installation(&self) -> Result<()>;
}

/// Process lifecycle for a singleton service.
pub trait SingletonProcess: SingletonIdentity {
    async fn start_process(
        &self,
        emitter: EventEmitter,
        pool: &SqlitePool,
        running: Arc<RwLock<Option<RunningSingleton>>>,
        logs: Arc<parking_lot::RwLock<VecDeque<String>>>,
    ) -> Result<()>;
    async fn stop_process(&self, running: Arc<RwLock<Option<RunningSingleton>>>);
}

/// Lifecycle hooks for a singleton service.
///
/// Default implementations are provided. Override selectively (e.g. Garage
/// overrides `handle_auto_start`, `post_start`, and `on_port_changed`).
pub trait SingletonHooks: SingletonProcess {
    async fn handle_auto_start(
        &self,
        emitter: &EventEmitter,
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

        crate::domain::services::core::auto_start::try_auto_start(
            self.service_id().display_name(),
            || {
                self.start_process(
                    emitter.clone(),
                    pool,
                    state.running.clone(),
                    state.logs.clone(),
                )
            },
        )
        .await;
        Ok(())
    }

    async fn post_start(
        &self,
        _pool: &SqlitePool,
        _config: &Self::Config,
        _state: &StandardServiceState,
    ) -> Result<()> {
        Ok(())
    }

    async fn on_port_changed(&self, _new_port: u16, _config: &Self::Config) -> Result<()> {
        Ok(())
    }
}

/// Composite super-trait combining all singleton service capabilities.
///
/// Uses [`Installable`] for download mechanics instead of a dedicated downloader trait.
pub trait SingletonOps:
    SingletonRepository
    + SingletonBinaryOps
    + Installable<Metadata = ServiceMetadata>
    + SingletonProcess
    + SingletonHooks
{
}

impl<T> SingletonOps for T where
    T: SingletonRepository
        + SingletonBinaryOps
        + Installable<Metadata = ServiceMetadata>
        + SingletonProcess
        + SingletonHooks
{
}
