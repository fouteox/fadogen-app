//! PHP-FPM management module.
//!
//! Handles configuration generation and process lifecycle for PHP-FPM.

use crate::db;
use crate::error::{AppError, Result};
use crate::paths;
use crate::AppState;
use log::{debug, error, info};

use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use std::collections::HashMap;
use std::sync::Arc;
use tauri::{AppHandle, State};
use tauri_plugin_shell::process::{CommandChild, CommandEvent};
use tauri_plugin_shell::ShellExt;
use tokio::sync::RwLock;

// ============================================================================
// CONSTANTS
// ============================================================================

/// Available PHP versions (bundled as sidecars).
const AVAILABLE_VERSIONS: &[&str] = &["8.3", "8.4", "8.5"];

// ============================================================================
// MODELS
// ============================================================================

/// Represents an available PHP version.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PhpVersion {
    pub version: String,
    pub short: String,
    pub is_default: bool,
    pub fpm_status: FpmStatus,
}

/// PHP-FPM process status.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum FpmStatus {
    Stopped,
    Running,
}

/// Tracks a running PHP-FPM process.
pub struct RunningFpm {
    pub child: CommandChild,
}

// ============================================================================
// HELPERS
// ============================================================================

use crate::paths::version_short;

// ============================================================================
// CONFIG GENERATION
// ============================================================================

/// Generates php.ini if it doesn't exist.
fn ensure_php_ini(version: &str) -> Result<()> {
    let config_dir = paths::php_config_dir(version)?;
    std::fs::create_dir_all(&config_dir)?;

    let ini_path = config_dir.join("php.ini");

    if ini_path.exists() {
        return Ok(());
    }

    let content = r#"; Fadogen PHP configuration
; Auto-generated - edit freely

; === Stability ===
pcre.jit=0

; === Performance ===
output_buffering=4096

; === Development ===
display_errors=On
error_reporting=E_ALL

; === Timezone ===
date.timezone=UTC

; === Limits ===
upload_max_filesize=64M
post_max_size=64M
memory_limit=256M
"#;

    std::fs::write(&ini_path, content)
        .map_err(|e| AppError::ConfigGeneration(format!("php.ini: {}", e)))?;

    Ok(())
}

/// Generates php-fpm.conf if it doesn't exist.
fn ensure_fpm_conf(version: &str) -> Result<()> {
    let config_dir = paths::php_config_dir(version)?;
    std::fs::create_dir_all(&config_dir)?;

    let conf_path = config_dir.join("php-fpm.conf");

    if conf_path.exists() {
        return Ok(());
    }

    let short = version_short(version);
    let socket_path = paths::php_socket_path(version)?;

    let content = format!(
        r#"[global]
daemonize = no
error_log = /dev/stderr
log_level = notice

[fadogen_{short}]
listen = {socket}
listen.mode = 0600

pm = dynamic
pm.max_children = 5
pm.start_servers = 2
pm.min_spare_servers = 1
pm.max_spare_servers = 3
pm.max_requests = 500

catch_workers_output = yes
request_terminate_timeout = 30s
"#,
        short = short,
        socket = socket_path.display()
    );

    std::fs::write(&conf_path, content)
        .map_err(|e| AppError::ConfigGeneration(format!("php-fpm.conf: {}", e)))?;

    Ok(())
}

/// Ensures all config files exist for a version.
fn ensure_configs(version: &str) -> Result<()> {
    paths::ensure_dirs()?;
    ensure_php_ini(version)?;
    ensure_fpm_conf(version)?;
    Ok(())
}

// ============================================================================
// DATABASE HELPERS
// ============================================================================

async fn set_default_version_in_db(pool: &SqlitePool, version: &str) -> Result<()> {
    sqlx::query("INSERT OR REPLACE INTO settings (key, value) VALUES ('php_default_version', ?)")
        .bind(version)
        .execute(pool)
        .await?;

    Ok(())
}

// ============================================================================
// PROCESS MANAGEMENT (INTERNAL)
// ============================================================================

/// Starts PHP-FPM for a version (internal implementation).
/// Public so caddy.rs can call it when starting services.
pub async fn start_fpm_internal(
    app: &AppHandle,
    version: &str,
    running_fpm: Arc<RwLock<HashMap<String, RunningFpm>>>,
) -> Result<()> {
    let short = version_short(version);
    info!("[PHP-FPM {}] Starting...", version);

    // Check if already running
    {
        let fpm_map = running_fpm.read().await;
        if fpm_map.contains_key(&short) {
            debug!("[PHP-FPM {}] Already running, skipping", version);
            return Ok(()); // Not an error - just skip if already running
        }
    }

    // Ensure config files exist
    debug!("[PHP-FPM {}] Ensuring config files exist...", version);
    ensure_configs(version)?;

    // Build paths
    let config_dir = paths::php_config_dir(version)?;
    let fpm_conf_path = config_dir.join("php-fpm.conf");
    let socket_path = paths::php_socket_path(version)?;
    debug!("[PHP-FPM {}] Config: {}", version, fpm_conf_path.display());
    debug!("[PHP-FPM {}] Socket: {}", version, socket_path.display());

    // Check if there's a stale PHP-FPM process using lsof on the socket
    if let Ok(output) = std::process::Command::new("lsof")
        .arg(socket_path.to_str().unwrap())
        .output()
    {
        if output.status.success() && !output.stdout.is_empty() {
            debug!("[PHP-FPM {}] Found process using socket, killing...", version);
            let _ = std::process::Command::new("pkill")
                .args(["-f", &format!("php{}-fpm", short)])
                .output();
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }

    // Remove stale socket file if it exists
    if socket_path.exists() {
        debug!("[PHP-FPM {}] Removing stale socket file", version);
        let _ = std::fs::remove_file(&socket_path);
    }

    // Sidecar name (Rust uses basename, not full path from externalBin)
    let sidecar_name = format!("php{}-fpm", short);
    debug!("[PHP-FPM {}] Sidecar: {}", version, sidecar_name);

    // Spawn PHP-FPM
    let (mut rx, child) = app
        .shell()
        .sidecar(&sidecar_name)
        .map_err(|e| {
            error!("[PHP-FPM {}] Sidecar not found: {}", version, e);
            AppError::PhpNotFound(format!("{}: {}", version, e))
        })?
        .args([
            "--nodaemonize",
            "--force-stderr",
            "--fpm-config",
            fpm_conf_path.to_str().unwrap(),
            "-c",
            config_dir.to_str().unwrap(),
        ])
        .spawn()
        .map_err(|e| {
            error!("[PHP-FPM {}] Spawn failed: {}", version, e);
            AppError::Io(std::io::Error::other(e))
        })?;

    // Spawn task to log PHP-FPM output
    let version_clone = version.to_string();
    tauri::async_runtime::spawn(async move {
        while let Some(event) = rx.recv().await {
            match event {
                CommandEvent::Stdout(line) => {
                    info!("[PHP-FPM {} stdout] {}", version_clone, String::from_utf8_lossy(&line));
                }
                CommandEvent::Stderr(line) => {
                    let msg = String::from_utf8_lossy(&line);
                    if msg.contains("error") || msg.contains("ERROR") || msg.contains("Fatal") {
                        error!("[PHP-FPM {} stderr] {}", version_clone, msg);
                    } else {
                        info!("[PHP-FPM {} stderr] {}", version_clone, msg);
                    }
                }
                CommandEvent::Terminated(status) => {
                    info!("[PHP-FPM {}] Process terminated: {:?}", version_clone, status);
                }
                _ => {}
            }
        }
    });

    // Store in running map
    {
        let mut fpm_map = running_fpm.write().await;
        fpm_map.insert(short, RunningFpm { child });
    }

    info!("[PHP-FPM {}] Started successfully", version);
    Ok(())
}

/// Stops PHP-FPM for a version (internal implementation).
async fn stop_fpm_internal(
    version: &str,
    running_fpm: Arc<RwLock<HashMap<String, RunningFpm>>>,
) -> Result<()> {
    let short = version_short(version);

    let mut fpm_map = running_fpm.write().await;

    if let Some(running) = fpm_map.remove(&short) {
        running
            .child
            .kill()
            .map_err(|e| AppError::Io(std::io::Error::other(e)))?;
        Ok(())
    } else {
        Err(AppError::FpmNotRunning(version.to_string()))
    }
}

/// Stops all running PHP-FPM processes (for shutdown).
pub async fn stop_all_fpm_internal(running_fpm: Arc<RwLock<HashMap<String, RunningFpm>>>) {
    let mut fpm_map = running_fpm.write().await;

    for (_, running) in fpm_map.drain() {
        let _ = running.child.kill();
    }
}

// ============================================================================
// TAURI COMMANDS
// ============================================================================

/// Lists all available PHP versions with their status.
#[tauri::command]
pub async fn list_php_versions(state: State<'_, AppState>) -> Result<Vec<PhpVersion>> {
    let default_version = db::get_default_php_version(&state.db).await?;
    let fpm_map = state.running_fpm.read().await;

    let versions = AVAILABLE_VERSIONS
        .iter()
        .map(|&v| {
            let short = version_short(v);
            PhpVersion {
                version: v.to_string(),
                short: short.clone(),
                is_default: v == default_version,
                fpm_status: if fpm_map.contains_key(&short) {
                    FpmStatus::Running
                } else {
                    FpmStatus::Stopped
                },
            }
        })
        .collect();

    Ok(versions)
}

/// Gets the current default PHP version.
#[tauri::command]
pub async fn get_default_php_version(state: State<'_, AppState>) -> Result<String> {
    db::get_default_php_version(&state.db).await
}

/// Sets the default PHP version.
#[tauri::command]
pub async fn set_default_php_version(version: String, state: State<'_, AppState>) -> Result<()> {
    if !AVAILABLE_VERSIONS.contains(&version.as_str()) {
        return Err(AppError::PhpNotFound(version));
    }

    set_default_version_in_db(&state.db, &version).await
}

/// Starts PHP-FPM for a specific version.
#[tauri::command]
pub async fn start_php_fpm(
    app: AppHandle,
    version: String,
    state: State<'_, AppState>,
) -> Result<()> {
    if !AVAILABLE_VERSIONS.contains(&version.as_str()) {
        return Err(AppError::PhpNotFound(version));
    }

    start_fpm_internal(&app, &version, state.running_fpm.clone()).await
}

/// Stops PHP-FPM for a specific version.
#[tauri::command]
pub async fn stop_php_fpm(version: String, state: State<'_, AppState>) -> Result<()> {
    stop_fpm_internal(&version, state.running_fpm.clone()).await
}

/// Stops all running PHP-FPM processes.
#[tauri::command]
pub async fn stop_all_php_fpm(state: State<'_, AppState>) -> Result<()> {
    stop_all_fpm_internal(state.running_fpm.clone()).await;
    Ok(())
}

/// Gets the status of PHP-FPM for a specific version.
#[tauri::command]
pub async fn get_php_fpm_status(version: String, state: State<'_, AppState>) -> Result<FpmStatus> {
    let short = version_short(&version);
    let fpm_map = state.running_fpm.read().await;

    if fpm_map.contains_key(&short) {
        Ok(FpmStatus::Running)
    } else {
        Ok(FpmStatus::Stopped)
    }
}
