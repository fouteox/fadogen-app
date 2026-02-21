//! Typesense process management.

use super::model::TYPESENSE_API_KEY;
use super::repository;
use crate::domain::services::common::RunningSingleton;
use crate::domain::services::port_check;
use crate::domain::services::process::{spawn_singleton, stop_service, PrimaryStream};
use crate::domain::services::ServiceId;
use crate::error::{AppError, Result};
use crate::infrastructure::{command::silent_cmd, paths};
use log::{debug, info};
use sqlx::SqlitePool;
use std::collections::VecDeque;
use std::sync::Arc;
use tokio::sync::RwLock;

const SERVICE: ServiceId = ServiceId::Typesense;

/// Starts the Typesense search server.
pub async fn start_typesense_internal(
    app: tauri::AppHandle,
    pool: &SqlitePool,
    running_typesense: Arc<RwLock<Option<RunningSingleton>>>,
    typesense_logs: Arc<parking_lot::RwLock<VecDeque<String>>>,
) -> Result<()> {
    info!("[Typesense] Starting server...");

    let config = repository::get_config(pool)
        .await?
        .ok_or_else(|| AppError::ServiceNotFound("Typesense not installed".to_string()))?;

    let port = config.port;
    port_check::require_available(port, SERVICE.display_name())?;

    let binary_path = paths::typesense_binary_path()?;
    let data_dir = paths::typesense_data_dir()?;

    debug!("[Typesense] Binary: {}", binary_path.display());
    debug!("[Typesense] Data dir: {}", data_dir.display());

    if !binary_path.exists() {
        return Err(AppError::ServiceInitFailed(format!(
            "Typesense binary not found at {}",
            binary_path.display()
        )));
    }

    std::fs::create_dir_all(&data_dir)?;

    let mut cmd = silent_cmd(&binary_path);
    cmd.args([
        &format!("--data-dir={}", data_dir.display()),
        &format!("--api-key={}", TYPESENSE_API_KEY),
        &format!("--listen-port={}", port),
        "--enable-cors",
    ]);

    let spawned = spawn_singleton(
        SERVICE,
        &running_typesense,
        cmd,
        app,
        typesense_logs,
        PrimaryStream::Stderr,
    )
    .await?;

    info!("[Typesense] Listening on port {}", port);

    *running_typesense.write().await = Some(RunningSingleton {
        child: spawned.child,
        pid: spawned.pid,
        port,
    });

    info!("[Typesense] Started successfully");
    Ok(())
}

/// Stops Typesense (internal implementation).
pub async fn stop_typesense_internal(running_typesense: Arc<RwLock<Option<RunningSingleton>>>) {
    stop_service(running_typesense, SERVICE).await;
}
