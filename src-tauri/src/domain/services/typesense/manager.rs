//! Typesense process management.

use super::model::TYPESENSE_API_KEY;
use super::repository;
use crate::domain::services::core::ServiceId;
use crate::domain::services::core::port_check;
use crate::domain::services::core::process::{
    PrimaryStream, SINGLETON_READY_TIMEOUT, SingletonProcess, spawn_singleton,
};
use crate::domain::services::error::{Result, ServiceError};
use crate::domain::services::singleton::RunningSingleton;
use crate::infra::{command::silent_cmd, paths};
use crate::shared::event_emitter::EventEmitter;
use log::{debug, info};
use sqlx::SqlitePool;
use std::collections::VecDeque;
use std::sync::Arc;
use tokio::sync::RwLock;

pub const SERVICE: ServiceId = ServiceId::Typesense;

/// Starts the Typesense search server.
pub async fn start_typesense_internal(
    emitter: EventEmitter,
    pool: &SqlitePool,
    running_typesense: Arc<RwLock<Option<RunningSingleton>>>,
    typesense_logs: Arc<parking_lot::RwLock<VecDeque<String>>>,
) -> Result<()> {
    info!("[Typesense] Starting server...");

    let config = repository::get_config(pool)
        .await?
        .ok_or_else(|| ServiceError::NotFound("Typesense not installed".to_string()))?;

    let port = config.port;
    port_check::require_available(port, SERVICE.display_name())?;

    let binary_path = paths::typesense_binary_path()?;
    let data_dir = paths::typesense_data_dir()?;

    debug!("[Typesense] Binary: {}", binary_path.display());
    debug!("[Typesense] Data dir: {}", data_dir.display());

    if !binary_path.exists() {
        return Err(ServiceError::InitFailed(format!(
            "Typesense binary not found at {}",
            binary_path.display()
        )));
    }

    std::fs::create_dir_all(&data_dir)?;

    let mut cmd = silent_cmd(&binary_path);
    cmd.args([
        &format!("--data-dir={}", data_dir.display()),
        &format!("--api-key={}", TYPESENSE_API_KEY),
        &format!("--api-port={}", port),
        "--api-address=127.0.0.1",
        "--peering-address=127.0.0.1",
        "--enable-cors",
    ]);

    spawn_singleton(
        SingletonProcess {
            service: SERVICE,
            command: cmd,
            primary: PrimaryStream::Stderr,
            ready_timeout: SINGLETON_READY_TIMEOUT,
        },
        &running_typesense,
        emitter,
        typesense_logs,
        move |pid| port_check::is_listening_as(port, pid),
        |spawned| RunningSingleton {
            child: spawned.child,
            pid: spawned.pid,
        },
    )
    .await
}
