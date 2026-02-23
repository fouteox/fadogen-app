//! Garage process management.

use super::repository;
use crate::domain::services::core::ServiceId;
use crate::domain::services::core::port_check;
use crate::domain::services::core::process::{PrimaryStream, spawn_singleton, stop_service};
use crate::domain::services::error::{Result, ServiceError};
use crate::domain::services::singleton::RunningSingleton;
use crate::infra::error::InfraError;
use crate::infra::{command::silent_cmd, paths};
use crate::shared::event_emitter::EventEmitter;
use log::{debug, info};
use sqlx::SqlitePool;
use std::collections::VecDeque;
use std::sync::Arc;
use tokio::sync::RwLock;

const SERVICE: ServiceId = ServiceId::Garage;

/// Starts the Garage S3 server.
pub async fn start_garage_internal(
    emitter: EventEmitter,
    pool: &SqlitePool,
    running_garage: Arc<RwLock<Option<RunningSingleton>>>,
    garage_logs: Arc<parking_lot::RwLock<VecDeque<String>>>,
) -> Result<()> {
    info!("[Garage] Starting server...");

    let config = repository::get_config(pool)
        .await?
        .ok_or_else(|| ServiceError::NotFound("Garage not installed".to_string()))?;

    let s3_port = config.s3_port;
    let rpc_port = s3_port + 1;
    let admin_port = s3_port + 3;

    port_check::require_available(s3_port, SERVICE.display_name())?;
    port_check::require_available(rpc_port, SERVICE.display_name())?;
    port_check::require_available(admin_port, SERVICE.display_name())?;

    let binary_path = paths::garage_binary_path()?;
    let config_path = paths::garage_config_path()?;

    debug!("[Garage] Binary: {}", binary_path.display());
    debug!("[Garage] Config: {}", config_path.display());

    if !binary_path.exists() {
        return Err(ServiceError::InitFailed(format!(
            "Garage binary not found at {}",
            binary_path.display()
        )));
    }

    if !config_path.exists() {
        return Err(ServiceError::InitFailed(
            "Garage config not found - installation may be corrupted".to_string(),
        ));
    }

    let mut cmd = silent_cmd(&binary_path);
    cmd.args([
        "-c",
        config_path
            .to_str()
            .ok_or_else(|| InfraError::Path("Non-UTF8 Garage config path".into()))?,
        "server",
    ]);

    let spawned = spawn_singleton(
        SERVICE,
        &running_garage,
        cmd,
        emitter,
        garage_logs,
        PrimaryStream::Stderr,
    )
    .await?;

    info!(
        "[Garage] Listening (S3: {}, RPC: {}, Admin: {})",
        s3_port, rpc_port, admin_port
    );

    *running_garage.write().await = Some(RunningSingleton {
        child: spawned.child,
        pid: spawned.pid,
        port: s3_port,
    });

    info!("[Garage] Started successfully");
    Ok(())
}

/// Stops Garage (internal implementation).
pub async fn stop_garage_internal(running_garage: Arc<RwLock<Option<RunningSingleton>>>) {
    stop_service(running_garage, SERVICE).await;
}
