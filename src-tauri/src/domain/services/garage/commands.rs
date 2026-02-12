//! Tauri commands for Garage management.

use super::model::{GarageConfig, GarageStatusResponse, GARAGE_DEFAULT_S3_PORT};
use super::{config, download, initializer, manager, repository};
use crate::domain::services::common::{
    self, ServiceMetadata, SingletonConfig, SingletonOps, StandardServiceState,
};
use crate::domain::services::ServiceId;
use crate::domain::settings::repository::get_dev_mode;
use crate::domain::settings::DevMode;
use crate::error::Result;
use crate::singleton_trivial_commands;
use crate::AppState;
use sqlx::SqlitePool;
use std::collections::VecDeque;
use std::sync::Arc;
use tauri::State;
use tokio::sync::RwLock;

struct GarageOps;

impl SingletonOps for GarageOps {
    type Config = GarageConfig;

    fn service_id(&self) -> ServiceId {
        ServiceId::Garage
    }

    fn default_port(&self) -> u16 {
        GARAGE_DEFAULT_S3_PORT
    }

    fn build_config(&self, version: String, port: u16, auto_start: bool) -> Result<GarageConfig> {
        let rpc_secret = config::generate_rpc_secret();
        config::generate_config(port, &rpc_secret)?;

        Ok(GarageConfig {
            version,
            s3_port: port,
            auto_start,
            is_initialized: false,
            rpc_secret,
            installed_at: chrono::Utc::now().to_rfc3339(),
        })
    }

    async fn is_installed(&self, pool: &SqlitePool) -> Result<bool> {
        repository::is_installed(pool).await
    }

    async fn get_config(&self, pool: &SqlitePool) -> Result<Option<GarageConfig>> {
        repository::get_config(pool).await
    }

    async fn register(&self, pool: &SqlitePool, config: &GarageConfig) -> Result<()> {
        repository::register(pool, config).await
    }

    async fn unregister(&self, pool: &SqlitePool) -> Result<()> {
        repository::unregister(pool).await
    }

    async fn update_config_db(
        &self,
        pool: &SqlitePool,
        port: u16,
        auto_start: bool,
    ) -> Result<()> {
        repository::update_config(pool, port, auto_start).await
    }

    async fn update_version_db(&self, pool: &SqlitePool, version: &str) -> Result<()> {
        repository::update_version(pool, version).await
    }

    async fn fetch_metadata(&self) -> Result<ServiceMetadata> {
        download::fetch_metadata().await
    }

    async fn download_and_extract(
        &self,
        app: &tauri::AppHandle,
        meta: &ServiceMetadata,
    ) -> Result<()> {
        download::download_and_extract(app, meta).await
    }

    async fn remove_installation(&self) -> Result<()> {
        download::remove_installation().await
    }

    async fn start_process(
        &self,
        app: tauri::AppHandle,
        pool: &SqlitePool,
        running: Arc<RwLock<Option<common::RunningSingleton>>>,
        logs: Arc<parking_lot::RwLock<VecDeque<String>>>,
    ) -> Result<()> {
        manager::start_garage_internal(app, pool, running, logs).await
    }

    async fn stop_process(&self, running: Arc<RwLock<Option<common::RunningSingleton>>>) {
        manager::stop_garage_internal(running).await;
    }

    async fn handle_auto_start(
        &self,
        app: &tauri::AppHandle,
        pool: &SqlitePool,
        config: &GarageConfig,
        state: &StandardServiceState,
    ) -> Result<()> {
        if !config.auto_start() {
            return Ok(());
        }

        let mode = get_dev_mode(pool).await?;
        if mode == DevMode::Docker {
            return Ok(());
        }

        if let Err(e) = self
            .start_process(
                app.clone(),
                pool,
                state.running.clone(),
                state.logs.clone(),
            )
            .await
        {
            log::warn!("[Garage] Auto-start after installation failed: {}", e);
        } else if let Err(e) = initializer::initialize_cluster().await {
            log::error!("[Garage] Cluster initialization failed: {}", e);
            self.stop_process(state.running.clone()).await;
            return Err(e);
        } else {
            repository::mark_initialized(pool).await?;
        }

        Ok(())
    }

    async fn post_start(
        &self,
        pool: &SqlitePool,
        config: &GarageConfig,
        state: &StandardServiceState,
    ) -> Result<()> {
        if config.is_initialized {
            return Ok(());
        }

        if let Err(e) = initializer::initialize_cluster().await {
            log::error!("[Garage] Cluster initialization failed: {}", e);
            *state.startup_error.write().await = serde_json::to_value(&e).ok();
            return Err(e);
        }

        repository::mark_initialized(pool).await
    }

    async fn on_port_changed(&self, new_port: u16, config: &GarageConfig) -> Result<()> {
        config::generate_config(new_port, &config.rpc_secret)
    }
}

#[tauri::command]
pub async fn get_garage_status(state: State<'_, AppState>) -> Result<GarageStatusResponse> {
    common::get_status(&GarageOps, &state.db, &state.garage).await
}

#[tauri::command]
pub async fn install_garage(
    state: State<'_, AppState>,
    app: tauri::AppHandle,
    s3_port: Option<u16>,
    auto_start: Option<bool>,
) -> Result<GarageStatusResponse> {
    common::install(
        &GarageOps,
        &app,
        &state.db,
        &state.garage,
        &state.caddy.running,
        s3_port,
        auto_start,
    )
    .await
}

#[tauri::command]
pub async fn remove_garage(state: State<'_, AppState>) -> Result<()> {
    common::remove(&GarageOps, &state.garage, &state.caddy.running, &state.db).await
}

#[tauri::command]
pub async fn start_garage(state: State<'_, AppState>, app: tauri::AppHandle) -> Result<()> {
    common::start(&GarageOps, app, &state.db, &state.garage).await
}

singleton_trivial_commands!(garage, garage);

#[tauri::command]
pub async fn update_garage_config(
    state: State<'_, AppState>,
    app: tauri::AppHandle,
    s3_port: u16,
    auto_start: bool,
) -> Result<()> {
    common::update_config(
        &GarageOps,
        &state.db,
        &state.garage,
        &state.caddy.running,
        s3_port,
        auto_start,
        app,
    )
    .await
}

#[tauri::command]
pub async fn check_garage_update(state: State<'_, AppState>) -> Result<Option<String>> {
    common::check_update(&GarageOps, &state.db, &state.garage).await
}

#[tauri::command]
pub async fn update_garage(
    state: State<'_, AppState>,
    app: tauri::AppHandle,
) -> Result<GarageStatusResponse> {
    common::update_service(&GarageOps, &app, &state.db, &state.garage).await
}
