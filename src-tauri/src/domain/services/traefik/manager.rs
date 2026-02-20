//! Traefik container lifecycle management.

use log::{debug, error, info, warn};
use std::process::Stdio;
use tauri::{AppHandle, Manager};

use crate::domain::services::port_check;
use crate::domain::services::process::{setup_process_logging, LoggingConfig, PrimaryStream};
use crate::domain::services::ServiceId;
use crate::error::{AppError, Result};
use crate::infrastructure::command::silent_cmd;
use crate::infrastructure::paths::traefik_config_dir;
use crate::AppState;

use super::config::{
    ensure_traefik_configs, get_compose_env, SPIN_NETWORK_NAME, TRAEFIK_CONTAINER_NAME,
};

const SERVICE: ServiceId = ServiceId::Traefik;

/// Maximum number of Traefik log lines to keep in buffer.
const MAX_TRAEFIK_LOGS: usize = 100;

/// Starts the Traefik container.
pub async fn start_traefik(app: &AppHandle) -> Result<()> {
    info!("[Traefik] Starting container...");

    if is_traefik_running() {
        debug!("[Traefik] Already running");
        let state = app.state::<AppState>();
        *state.traefik.running.write().await = true;
        return Ok(());
    }

    if let Some(user) = port_check::check_port(80)? {
        return Err(AppError::PortInUse {
            port: 80,
            process_info: user.process_name,
        });
    }

    if let Some(user) = port_check::check_port(443)? {
        return Err(AppError::PortInUse {
            port: 443,
            process_info: user.process_name,
        });
    }

    let compose_path = ensure_traefik_configs()?;
    let env_vars = get_compose_env()?;

    let _ = silent_cmd("docker")
        .args(["network", "create", SPIN_NETWORK_NAME])
        .output();

    let output = silent_cmd("docker")
        .args([
            "compose",
            "-f",
            compose_path
                .to_str()
                .ok_or_else(|| AppError::TraefikStartFailed("Non-UTF8 compose path".into()))?,
            "up",
            "-d",
        ])
        .envs(env_vars)
        .output()
        .map_err(|e| AppError::TraefikStartFailed(e.to_string()))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        error!("[Traefik] Failed to start: {}", stderr);
        return Err(AppError::TraefikStartFailed(stderr.to_string()));
    }

    let state = app.state::<AppState>();
    *state.traefik.running.write().await = true;
    start_log_streaming(app, &state).await;

    info!("[Traefik] Container started successfully");
    Ok(())
}

/// Stops the Traefik container.
pub async fn stop_traefik(app: &AppHandle) -> Result<()> {
    info!("[Traefik] Stopping container...");

    let state = app.state::<AppState>();

    stop_log_streaming(&state).await;

    let compose_path = traefik_config_dir()?.join("compose.traefik.yaml");

    if !compose_path.exists() {
        let _ = silent_cmd("docker")
            .args(["stop", TRAEFIK_CONTAINER_NAME])
            .output();
        let _ = silent_cmd("docker")
            .args(["rm", TRAEFIK_CONTAINER_NAME])
            .output();
    } else {
        let env_vars = get_compose_env().unwrap_or_default();

        let output = silent_cmd("docker")
            .args([
                "compose",
                "-f",
                compose_path
                    .to_str()
                    .ok_or_else(|| AppError::TraefikStopFailed("Non-UTF8 compose path".into()))?,
                "down",
            ])
            .envs(env_vars)
            .output()
            .map_err(|e| AppError::TraefikStopFailed(e.to_string()))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            error!("[Traefik] Failed to stop: {}", stderr);
        }
    }

    *state.traefik.running.write().await = false;

    info!("[Traefik] Container stopped");
    Ok(())
}

/// Checks if the Traefik container is running.
pub fn is_traefik_running() -> bool {
    silent_cmd("docker")
        .args([
            "ps",
            "--filter",
            &format!("name={}", TRAEFIK_CONTAINER_NAME),
            "--format",
            "{{.Names}}",
        ])
        .output()
        .map(|o| {
            let stdout = String::from_utf8_lossy(&o.stdout);
            stdout.trim() == TRAEFIK_CONTAINER_NAME
        })
        .unwrap_or(false)
}

/// Starts streaming logs from the Traefik container.
async fn start_log_streaming(app: &AppHandle, state: &tauri::State<'_, AppState>) {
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
                    app: app.clone(),
                    event_name: SERVICE.log_event(),
                    buffer: Some(state.traefik.logs.clone()),
                    max_lines: MAX_TRAEFIK_LOGS,
                    service_name: SERVICE.display_name().to_string(),
                    primary: PrimaryStream::Stderr,
                },
            );

            *state.traefik.log_process.write().await = Some(child);
            info!("[Traefik] Log streaming started");
        }
        Err(e) => {
            warn!("[Traefik] Failed to start log streaming: {}", e);
        }
    }
}

/// Stops the log streaming process.
async fn stop_log_streaming(state: &tauri::State<'_, AppState>) {
    let mut process_guard = state.traefik.log_process.write().await;
    if let Some(mut child) = process_guard.take() {
        info!("[Traefik] Stopping log streaming...");
        let _ = child.kill();
        let _ = child.wait();
        info!("[Traefik] Log streaming stopped");
    }
}
