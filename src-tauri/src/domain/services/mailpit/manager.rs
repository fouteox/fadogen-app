//! Mailpit process management.
//!
//! Handles starting and stopping the Mailpit email testing server.

use super::model::{MAILPIT_SMTP_PORT, MAILPIT_UI_PORT, RunningMailpit};
use crate::domain::services::core::ServiceId;
use crate::domain::services::core::port_check;
use crate::domain::services::core::process::{
    PrimaryStream, SINGLETON_READY_TIMEOUT, SingletonProcess, spawn_singleton,
};
use crate::domain::services::error::{Result, ServiceError};
use crate::infra::error::InfraError;
use crate::infra::{command::silent_cmd, paths};
use crate::shared::event_emitter::EventEmitter;
use log::{debug, info};
use std::collections::VecDeque;
use std::sync::Arc;
use tokio::sync::RwLock;

pub const SERVICE: ServiceId = ServiceId::Mailpit;

/// Starts Mailpit email server.
///
/// Mailpit captures all outgoing emails for local development testing.
/// It provides a web UI at http://127.0.0.1:8025 and SMTP on port 1025.
pub async fn start_mailpit_internal(
    emitter: EventEmitter,
    running_mailpit: Arc<RwLock<Option<RunningMailpit>>>,
    mailpit_logs: Arc<parking_lot::RwLock<VecDeque<String>>>,
) -> Result<()> {
    info!("[Mailpit] Starting server...");

    port_check::require_available(MAILPIT_SMTP_PORT, SERVICE.display_name())?;
    port_check::require_available(MAILPIT_UI_PORT, SERVICE.display_name())?;

    let mailpit_binary = paths::mailpit_binary_path()?;
    let data_dir = paths::mailpit_data_dir()?;
    debug!("[Mailpit] Binary path: {}", mailpit_binary.display());
    debug!("[Mailpit] Data directory: {}", data_dir.display());

    if !mailpit_binary.exists() {
        return Err(ServiceError::InitFailed(
            "Mailpit binary not found".to_string(),
        ));
    }

    std::fs::create_dir_all(&data_dir)?;

    let db_path = data_dir.join("mailpit.db");
    let mut cmd = silent_cmd(&mailpit_binary);
    cmd.args([
        "--db-file",
        db_path
            .to_str()
            .ok_or_else(|| InfraError::Path("Non-UTF8 Mailpit DB path".into()))?,
        "--smtp",
        &format!("127.0.0.1:{}", MAILPIT_SMTP_PORT),
        "--listen",
        &format!("127.0.0.1:{}", MAILPIT_UI_PORT),
    ]);

    spawn_singleton(
        SingletonProcess {
            service: SERVICE,
            command: cmd,
            primary: PrimaryStream::Stdout,
            ready_timeout: SINGLETON_READY_TIMEOUT,
        },
        &running_mailpit,
        emitter,
        mailpit_logs,
        |pid| {
            Ok(port_check::is_listening_as(MAILPIT_SMTP_PORT, pid)?
                && port_check::is_listening_as(MAILPIT_UI_PORT, pid)?)
        },
        |spawned| RunningMailpit {
            child: spawned.child,
            pid: spawned.pid,
        },
    )
    .await
}
