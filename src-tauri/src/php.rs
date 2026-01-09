//! PHP-FPM management module.
//!
//! All PHP versions are executed uniformly via std::process::Command
//! from ~/Library/Application Support/Fadogen/binaries/

use crate::db;
use crate::error::{AppError, Result};
use crate::paths;
use crate::AppState;
use log::{debug, error, info};

use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use tauri::State;
use tokio::sync::RwLock;

// ============================================================================
// CONSTANTS
// ============================================================================

/// PHP version bundled with the app (extracted at first launch).
pub const BUNDLED_VERSION: &str = "8.4";

/// All supported PHP versions.
const ALL_VERSIONS: &[&str] = &["8.3", "8.4", "8.5"];

// ============================================================================
// MODELS
// ============================================================================

/// Represents a PHP version with its status.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PhpVersion {
    pub version: String,
    pub short: String,
    pub is_default: bool,
    pub is_installed: bool,
    pub fpm_status: FpmStatus,
}

/// PHP-FPM process status.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum FpmStatus {
    Stopped,
    Running,
    NotInstalled,
}

/// Tracks a running PHP-FPM process.
pub struct RunningFpm {
    pub child: Child,
    pub pid: u32,
}

// ============================================================================
// HELPERS
// ============================================================================

use crate::paths::version_short;

/// Checks if a PHP version is installed (binary exists).
fn is_version_installed(version: &str) -> bool {
    if let Ok(binary_path) = paths::php_binary_path(version, paths::php_sapi_type()) {
        binary_path.exists()
    } else {
        false
    }
}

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
    let listen_address = paths::php_fpm_address(version);

    let content = format!(
        r#"[global]
daemonize = no
error_log = /dev/stderr
log_level = notice

[fadogen_{short}]
listen = {listen_address}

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
        listen_address = listen_address
    );

    std::fs::write(&conf_path, content)
        .map_err(|e| AppError::ConfigGeneration(format!("php-fpm.conf: {}", e)))?;

    Ok(())
}

/// Ensures all config files exist for a version.
fn ensure_configs(version: &str) -> Result<()> {
    paths::ensure_dirs()?;
    ensure_php_ini(version)?;
    // php-fpm.conf is only needed on Unix (Windows uses php-cgi with -b flag)
    #[cfg(not(windows))]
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

/// Starts PHP-FPM/CGI for a version using std::process::Command.
/// - Unix: php-fpm with config file
/// - Windows: php-cgi with -b flag
pub async fn start_fpm_internal(
    version: &str,
    running_fpm: Arc<RwLock<HashMap<String, RunningFpm>>>,
) -> Result<()> {
    let short = version_short(version);
    let sapi = paths::php_sapi_type();
    info!("[PHP-{} {}] Starting...", sapi.to_uppercase(), version);

    // Check if already running
    {
        let fpm_map = running_fpm.read().await;
        if fpm_map.contains_key(&short) {
            debug!("[PHP-{} {}] Already running, skipping", sapi.to_uppercase(), version);
            return Ok(());
        }
    }

    // Check if binary exists
    let binary_path = paths::php_binary_path(version, sapi)?;
    if !binary_path.exists() {
        return Err(AppError::PhpNotFound(format!(
            "PHP {} not installed (binary not found at {})",
            version,
            binary_path.display()
        )));
    }

    // Ensure config files exist
    debug!("[PHP-{} {}] Ensuring config files exist...", sapi.to_uppercase(), version);
    ensure_configs(version)?;

    let listen_address = paths::php_fpm_address(version);
    debug!("[PHP-{} {}] Listen: {}", sapi.to_uppercase(), version, listen_address);
    debug!("[PHP-{} {}] Binary: {}", sapi.to_uppercase(), version, binary_path.display());

    // Build command based on platform
    let mut cmd = Command::new(&binary_path);

    #[cfg(windows)]
    {
        // php-cgi -b 127.0.0.1:9084
        cmd.args(["-b", &listen_address]);
    }

    #[cfg(not(windows))]
    {
        // php-fpm --nodaemonize --force-stderr --fpm-config <path> -c <dir>
        let config_dir = paths::php_config_dir(version)?;
        let fpm_conf_path = config_dir.join("php-fpm.conf");
        debug!("[PHP-FPM {}] Config: {}", version, fpm_conf_path.display());
        cmd.args([
            "--nodaemonize",
            "--force-stderr",
            "--fpm-config",
            fpm_conf_path.to_str().unwrap(),
            "-c",
            config_dir.to_str().unwrap(),
        ]);
    }

    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            error!("[PHP-{} {}] Spawn failed: {}", sapi.to_uppercase(), version, e);
            AppError::Io(e)
        })?;

    let pid = child.id();
    info!("[PHP-FPM {}] Started with PID {}", version, pid);
    let _ = crate::pid::write_pid_file(&format!("php-{}", short), pid);

    // Spawn task to log stderr output
    if let Some(stderr) = child.stderr.take() {
        let version_clone = version.to_string();
        std::thread::spawn(move || {
            let reader = BufReader::new(stderr);
            for line in reader.lines().map_while(|r| r.ok()) {
                if line.contains("error") || line.contains("ERROR") || line.contains("Fatal") {
                    error!("[PHP-FPM {} stderr] {}", version_clone, line);
                } else {
                    info!("[PHP-FPM {} stderr] {}", version_clone, line);
                }
            }
        });
    }

    // Store in running map
    {
        let mut fpm_map = running_fpm.write().await;
        fpm_map.insert(short, RunningFpm { child, pid });
    }

    info!("[PHP-FPM {}] Started successfully", version);
    Ok(())
}

/// Gracefully stops a PHP-FPM/CGI process.
/// On Unix: sends SIGTERM to allow graceful shutdown of workers.
/// On Windows: uses kill() directly (no workers to stop).
fn graceful_stop(child: &mut Child, #[cfg_attr(windows, allow(unused))] pid: u32) {
    #[cfg(unix)]
    unsafe {
        libc::kill(pid as i32, libc::SIGTERM);
        std::thread::sleep(std::time::Duration::from_millis(100));
    }

    #[cfg(windows)]
    let _ = child.kill();

    let _ = child.wait();
}

/// Stops PHP-FPM for a version.
async fn stop_fpm_internal(
    version: &str,
    running_fpm: Arc<RwLock<HashMap<String, RunningFpm>>>,
) -> Result<()> {
    let short = version_short(version);

    let mut fpm_map = running_fpm.write().await;

    if let Some(mut running) = fpm_map.remove(&short) {
        info!("[PHP-FPM {}] Stopping PID {}...", version, running.pid);
        graceful_stop(&mut running.child, running.pid);
        let _ = crate::pid::remove_pid_file(&format!("php-{}", short));
        info!("[PHP-FPM {}] Stopped", version);
        Ok(())
    } else {
        Err(AppError::FpmNotRunning(version.to_string()))
    }
}

/// Stops all running PHP-FPM processes (for shutdown).
pub async fn stop_all_fpm_internal(running_fpm: Arc<RwLock<HashMap<String, RunningFpm>>>) {
    let mut fpm_map = running_fpm.write().await;

    for (short, mut running) in fpm_map.drain() {
        info!("[PHP-FPM {}] Stopping PID {}...", short, running.pid);
        graceful_stop(&mut running.child, running.pid);
        let _ = crate::pid::remove_pid_file(&format!("php-{}", short));
        info!("[PHP-FPM {}] Stopped", short);
    }
}

// ============================================================================
// TAURI COMMANDS
// ============================================================================

/// Lists all PHP versions with their status.
#[tauri::command]
pub async fn list_php_versions(state: State<'_, AppState>) -> Result<Vec<PhpVersion>> {
    let default_version = db::get_default_php_version(&state.db).await?;
    let installed = db::get_installed_php_versions(&state.db).await?;
    let fpm_map = state.running_fpm.read().await;

    let versions = ALL_VERSIONS
        .iter()
        .map(|&v| {
            let short = version_short(v);
            let is_installed = installed.contains(&v.to_string());

            let fpm_status = if !is_installed {
                FpmStatus::NotInstalled
            } else if fpm_map.contains_key(&short) {
                FpmStatus::Running
            } else {
                FpmStatus::Stopped
            };

            PhpVersion {
                version: v.to_string(),
                short: short.clone(),
                is_default: v == default_version,
                is_installed,
                fpm_status,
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
    if !ALL_VERSIONS.contains(&version.as_str()) {
        return Err(AppError::PhpNotFound(version));
    }

    // Check if version is installed
    if !is_version_installed(&version) {
        return Err(AppError::PhpNotFound(format!(
            "PHP {} is not installed",
            version
        )));
    }

    set_default_version_in_db(&state.db, &version).await
}

/// Starts PHP-FPM for a specific version.
#[tauri::command]
pub async fn start_php_fpm(version: String, state: State<'_, AppState>) -> Result<()> {
    if !ALL_VERSIONS.contains(&version.as_str()) {
        return Err(AppError::PhpNotFound(version));
    }

    start_fpm_internal(&version, state.running_fpm.clone()).await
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

    if !is_version_installed(&version) {
        return Ok(FpmStatus::NotInstalled);
    }

    let fpm_map = state.running_fpm.read().await;

    if fpm_map.contains_key(&short) {
        Ok(FpmStatus::Running)
    } else {
        Ok(FpmStatus::Stopped)
    }
}
