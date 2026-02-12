//! Tauri commands for Typesense management.

use super::model::{TypesenseConfig, TypesenseStatusResponse, TYPESENSE_DEFAULT_PORT};
use super::{download, manager, repository};
use crate::domain::services::common::{self, ServiceMetadata, SingletonOps};
use crate::domain::services::ServiceId;
use crate::error::Result;
use crate::singleton_trivial_commands;
use crate::AppState;
use sqlx::SqlitePool;
use std::collections::VecDeque;
use std::sync::Arc;
use tauri::State;
use tokio::sync::RwLock;

struct TypesenseOps;

impl SingletonOps for TypesenseOps {
    type Config = TypesenseConfig;

    fn service_id(&self) -> ServiceId {
        ServiceId::Typesense
    }

    fn default_port(&self) -> u16 {
        TYPESENSE_DEFAULT_PORT
    }

    fn build_config(
        &self,
        version: String,
        port: u16,
        auto_start: bool,
    ) -> Result<TypesenseConfig> {
        Ok(TypesenseConfig {
            version,
            port,
            auto_start,
            installed_at: chrono::Utc::now().to_rfc3339(),
        })
    }

    async fn is_installed(&self, pool: &SqlitePool) -> Result<bool> {
        repository::is_installed(pool).await
    }

    async fn get_config(&self, pool: &SqlitePool) -> Result<Option<TypesenseConfig>> {
        repository::get_config(pool).await
    }

    async fn register(&self, pool: &SqlitePool, config: &TypesenseConfig) -> Result<()> {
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
        manager::start_typesense_internal(app, pool, running, logs).await
    }

    async fn stop_process(&self, running: Arc<RwLock<Option<common::RunningSingleton>>>) {
        manager::stop_typesense_internal(running).await;
    }
}

#[tauri::command]
pub async fn get_typesense_status(state: State<'_, AppState>) -> Result<TypesenseStatusResponse> {
    common::get_status(&TypesenseOps, &state.db, &state.typesense).await
}

#[tauri::command]
pub async fn install_typesense(
    state: State<'_, AppState>,
    app: tauri::AppHandle,
    port: Option<u16>,
    auto_start: Option<bool>,
) -> Result<TypesenseStatusResponse> {
    common::install(
        &TypesenseOps,
        &app,
        &state.db,
        &state.typesense,
        &state.caddy.running,
        port,
        auto_start,
    )
    .await
}

#[tauri::command]
pub async fn remove_typesense(state: State<'_, AppState>) -> Result<()> {
    common::remove(
        &TypesenseOps,
        &state.typesense,
        &state.caddy.running,
        &state.db,
    )
    .await
}

#[tauri::command]
pub async fn start_typesense(state: State<'_, AppState>, app: tauri::AppHandle) -> Result<()> {
    common::start(&TypesenseOps, app, &state.db, &state.typesense).await
}

singleton_trivial_commands!(typesense, typesense);

#[tauri::command]
pub async fn update_typesense_config(
    state: State<'_, AppState>,
    app: tauri::AppHandle,
    port: u16,
    auto_start: bool,
) -> Result<()> {
    common::update_config(
        &TypesenseOps,
        &state.db,
        &state.typesense,
        &state.caddy.running,
        port,
        auto_start,
        app,
    )
    .await
}

#[tauri::command]
pub async fn check_typesense_update(state: State<'_, AppState>) -> Result<Option<String>> {
    common::check_update(&TypesenseOps, &state.db, &state.typesense).await
}

#[tauri::command]
pub async fn update_typesense(
    state: State<'_, AppState>,
    app: tauri::AppHandle,
) -> Result<TypesenseStatusResponse> {
    common::update_service(&TypesenseOps, &app, &state.db, &state.typesense).await
}
