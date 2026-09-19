//! Garage process management.

use super::model::GarageConfig;
use super::repository;
use crate::domain::services::core::ServiceId;
use crate::domain::services::core::port_check;
use crate::domain::services::core::process::{
    PrimaryStream, SINGLETON_READY_TIMEOUT, SingletonProcess, spawn_singleton,
};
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

pub const SERVICE: ServiceId = ServiceId::Garage;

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
    let (rpc_port, admin_port) = GarageConfig::derived_ports(s3_port)?;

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

    spawn_singleton(
        SingletonProcess {
            service: SERVICE,
            command: cmd,
            primary: PrimaryStream::Stderr,
            ready_timeout: SINGLETON_READY_TIMEOUT,
        },
        &running_garage,
        emitter,
        garage_logs,
        move |pid| port_check::is_listening_as(s3_port, pid),
        |spawned| RunningSingleton {
            child: spawned.child,
            pid: spawned.pid,
        },
    )
    .await
}
