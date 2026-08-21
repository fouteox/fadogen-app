//! Traefik container lifecycle management.

use log::{debug, error, info, warn};
use std::collections::VecDeque;
use std::process::{Child, Stdio};
use std::sync::Arc;
use tokio::sync::RwLock;

use crate::domain::services::core::ServiceId;
use crate::domain::services::core::port_check;
use crate::domain::services::core::process::{LoggingConfig, PrimaryStream, setup_process_logging};
use crate::domain::services::error::{Result, ServiceError};
use crate::infra::command::{silent_async_cmd, silent_cmd};
use crate::infra::paths::traefik_config_dir;
use crate::shared::event_emitter::EventEmitter;

use super::config::{
    SPIN_NETWORK_NAME, TRAEFIK_CONTAINER_NAME, ensure_traefik_configs, get_compose_env,
};

const SERVICE: ServiceId = ServiceId::Traefik;

/// Maximum number of Traefik log lines to keep in buffer.
const MAX_TRAEFIK_LOGS: usize = 100;

/// Starts the Traefik container.
pub async fn start_traefik(
    running: Arc<RwLock<bool>>,
    logs: Arc<parking_lot::RwLock<VecDeque<String>>>,
    log_process: Arc<RwLock<Option<Child>>>,
    emitter: &EventEmitter,
) -> Result<()> {
    info!("[Traefik] Starting container...");

    if is_traefik_running().await {
        debug!("[Traefik] Already running");
        *running.write().await = true;
        return Ok(());
    }

    if let Some(user) = port_check::check_port(80)? {
        return Err(ServiceError::PortInUse {
            port: 80,
            process_info: user.process_name,
        });
    }

    if let Some(user) = port_check::check_port(443)? {
        return Err(ServiceError::PortInUse {
            port: 443,
            process_info: user.process_name,
        });
    }

    let compose_path = ensure_traefik_configs()?;
    let env_vars = get_compose_env()?;

    let _ = silent_async_cmd("docker")
        .args(["network", "create", SPIN_NETWORK_NAME])
        .output()
        .await;

    let output = silent_async_cmd("docker")
        .args([
            "compose",
            "-f",
            compose_path
                .to_str()
                .ok_or_else(|| ServiceError::TraefikStartFailed("Non-UTF8 compose path".into()))?,
            "up",
            "-d",
        ])
        .envs(env_vars)
        .output()
        .await
        .map_err(|e| ServiceError::TraefikStartFailed(e.to_string()))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        error!("[Traefik] Failed to start: {}", stderr);
        return Err(ServiceError::TraefikStartFailed(stderr.to_string()));
    }

    *running.write().await = true;
    start_log_streaming(emitter, logs, log_process).await;

    info!("[Traefik] Container started successfully");
    Ok(())
}

/// Stops the Traefik container.
pub async fn stop_traefik(
    running: Arc<RwLock<bool>>,
    log_process: Arc<RwLock<Option<Child>>>,
) -> Result<()> {
    info!("[Traefik] Stopping container...");

    stop_log_streaming(log_process).await;

    let compose_path = traefik_config_dir()?.join("compose.traefik.yaml");

    if !compose_path.exists() {
        let _ = silent_async_cmd("docker")
            .args(["stop", TRAEFIK_CONTAINER_NAME])
            .output()
            .await;
        let _ = silent_async_cmd("docker")
            .args(["rm", TRAEFIK_CONTAINER_NAME])
            .output()
            .await;
    } else {
        let env_vars = get_compose_env().unwrap_or_default();

        let output = silent_async_cmd("docker")
            .args([
                "compose",
                "-f",
                compose_path.to_str().ok_or_else(|| {
                    ServiceError::TraefikStopFailed("Non-UTF8 compose path".into())
                })?,
                "down",
            ])
            .envs(env_vars)
            .output()
            .await
            .map_err(|e| ServiceError::TraefikStopFailed(e.to_string()))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            error!("[Traefik] Failed to stop: {}", stderr);
        }
    }

    *running.write().await = false;

    info!("[Traefik] Container stopped");
    Ok(())
}

/// Checks if the Traefik container is running.
pub async fn is_traefik_running() -> bool {
    silent_async_cmd("docker")
        .args([
            "ps",
            "--filter",
            &format!("name={}", TRAEFIK_CONTAINER_NAME),
            "--format",
            "{{.Names}}",
        ])
        .output()
        .await
        .map(|o| {
            let stdout = String::from_utf8_lossy(&o.stdout);
            stdout.trim() == TRAEFIK_CONTAINER_NAME
        })
        .unwrap_or(false)
}

/// Starts streaming logs from the Traefik container.
async fn start_log_streaming(
    emitter: &EventEmitter,
    logs: Arc<parking_lot::RwLock<VecDeque<String>>>,
    log_process: Arc<RwLock<Option<Child>>>,
) {
    info!("[Traefik] Starting log streaming...");

    match silent_cmd("docker")
        .args(["logs", "-f", "--tail", "100", TRAEFIK_CONTAINER_NAME])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(mut child) => {
            setup_process_logging(
                &mut child,
                LoggingConfig {
                    emitter: emitter.clone(),
                    event_name: SERVICE.log_event(),
                    buffer: Some(logs),
                    max_lines: MAX_TRAEFIK_LOGS,
                    service_name: SERVICE.display_name().to_string(),
                    primary: PrimaryStream::Stderr,
                },
            );

            *log_process.write().await = Some(child);
            info!("[Traefik] Log streaming started");
        }
        Err(e) => {
            warn!("[Traefik] Failed to start log streaming: {}", e);
        }
    }
}

/// Stops the log streaming process.
async fn stop_log_streaming(log_process: Arc<RwLock<Option<Child>>>) {
    let mut process_guard = log_process.write().await;
    if let Some(mut child) = process_guard.take() {
        info!("[Traefik] Stopping log streaming...");
        let _ = child.kill();
        let _ = child.wait();
        info!("[Traefik] Log streaming stopped");
    }
}
