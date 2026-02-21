//! Reverb process management.

use super::repository;
use crate::domain::services::common::RunningSingleton;
use crate::domain::services::port_check;
use crate::domain::services::process::{spawn_singleton, stop_service, PrimaryStream};
use crate::domain::services::ServiceId;
use crate::error::{AppError, Result};
use crate::infrastructure::paths;
use log::{debug, info};
use sqlx::SqlitePool;
use std::collections::VecDeque;
use std::sync::Arc;
use tokio::sync::RwLock;

const SERVICE: ServiceId = ServiceId::Reverb;

/// Starts the Reverb WebSocket server.
pub async fn start_reverb_internal(
    app: tauri::AppHandle,
    pool: &SqlitePool,
    running_reverb: Arc<RwLock<Option<RunningSingleton>>>,
    reverb_logs: Arc<parking_lot::RwLock<VecDeque<String>>>,
) -> Result<()> {
    info!("[Reverb] Starting server...");

    let config = repository::get_config(pool)
        .await?
        .ok_or_else(|| AppError::ServiceNotFound("Reverb not installed".to_string()))?;

    let port = config.port;
    port_check::require_available(port, SERVICE.display_name())?;

    let reverb_dir = paths::reverb_binary_dir()?;
    debug!("[Reverb] Binary dir: {}", reverb_dir.display());

    let default_php =
        crate::domain::services::php::repository::get_default_php_version(pool).await?;
    let php_binary = paths::php_binary_path(&default_php, "cli")?;

    if !php_binary.exists() {
        return Err(AppError::ServiceInitFailed(format!(
            "PHP {} CLI binary not found",
            default_php
        )));
    }

    let artisan_path = reverb_dir.join("artisan");
    if !artisan_path.exists() {
        return Err(AppError::ServiceInitFailed(
            "Reverb artisan not found - installation may be corrupted".to_string(),
        ));
    }

    debug!("[Reverb] Spawning process...");
    let mut cmd = paths::php_command(&default_php)?;
    cmd.current_dir(&reverb_dir).args([
        "artisan",
        "reverb:start",
        "--host=127.0.0.1",
        &format!("--port={}", port),
    ]);

    let spawned = spawn_singleton(
        SERVICE,
        &running_reverb,
        cmd,
        app,
        reverb_logs,
        PrimaryStream::Stdout,
    )
    .await?;

    info!("[Reverb] Listening on port {}", port);

    *running_reverb.write().await = Some(RunningSingleton {
        child: spawned.child,
        pid: spawned.pid,
        port,
    });

    info!("[Reverb] Started successfully");
    Ok(())
}

/// Stops Reverb (internal implementation).
pub async fn stop_reverb_internal(running_reverb: Arc<RwLock<Option<RunningSingleton>>>) {
    stop_service(running_reverb, SERVICE).await;
}
