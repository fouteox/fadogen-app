//! PHP-FPM/CGI process management.
//!
//! Handles starting, stopping, and monitoring PHP processes.
//! - Unix: php-fpm with config file
//! - Windows: php-cgi with -b flag

use super::config::ensure_configs;
use super::model::RunningFpm;
use crate::error::{AppError, Result};
use crate::infrastructure::{paths, pid};
use log::{debug, error, info, warn};
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use tokio::sync::RwLock;

/// Checks if a PHP version is installed (binary exists).
pub fn is_version_installed(version: &str) -> bool {
    if let Ok(binary_path) = paths::php_binary_path(version, paths::php_sapi_type()) {
        binary_path.exists()
    } else {
        false
    }
}

/// Starts PHP-FPM/CGI for a version using std::process::Command.
pub async fn start_fpm_internal(
    version: &str,
    running_fpm: Arc<RwLock<HashMap<String, RunningFpm>>>,
) -> Result<()> {
    let short = paths::version_short(version);
    let sapi = paths::php_sapi_type();
    info!("[PHP-{} {}] Starting...", sapi.to_uppercase(), version);

    // Check if already running
    {
        let fpm_map = running_fpm.read().await;
        if fpm_map.contains_key(&short) {
            debug!(
                "[PHP-{} {}] Already running, skipping",
                sapi.to_uppercase(),
                version
            );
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
    debug!(
        "[PHP-{} {}] Ensuring config files exist...",
        sapi.to_uppercase(),
        version
    );
    ensure_configs(version)?;

    let listen_address = paths::php_fpm_address(version);
    debug!(
        "[PHP-{} {}] Listen: {}",
        sapi.to_uppercase(),
        version,
        listen_address
    );
    debug!(
        "[PHP-{} {}] Binary: {}",
        sapi.to_uppercase(),
        version,
        binary_path.display()
    );

    // Build command based on platform
    let mut cmd = Command::new(&binary_path);

    let config_dir = paths::php_config_dir(version)?;

    #[cfg(windows)]
    {
        // php-cgi -b 127.0.0.1:9084 -c <config_dir>
        debug!("[PHP-CGI {}] Config: {}", version, config_dir.display());
        cmd.args(["-b", &listen_address, "-c", config_dir.to_str().unwrap()]);
    }

    #[cfg(not(windows))]
    {
        // php-fpm --nodaemonize --force-stderr --fpm-config <path> -c <dir>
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

    let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| {
        error!("[PHP-{} {}] Spawn failed: {}", sapi.to_uppercase(), version, e);
        AppError::Io(e)
    })?;

    let pid_num = child.id();
    info!("[PHP-FPM {}] Started with PID {}", version, pid_num);
    if let Err(e) = pid::write_pid_file(&format!("php-{}", short), pid_num) {
        warn!("[PHP-FPM {}] Failed to write PID file: {}", version, e);
    }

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
        fpm_map.insert(short, RunningFpm { child, pid: pid_num });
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
pub async fn stop_fpm_internal(
    version: &str,
    running_fpm: Arc<RwLock<HashMap<String, RunningFpm>>>,
) -> Result<()> {
    let short = paths::version_short(version);

    let mut fpm_map = running_fpm.write().await;

    if let Some(mut running) = fpm_map.remove(&short) {
        info!("[PHP-FPM {}] Stopping PID {}...", version, running.pid);
        graceful_stop(&mut running.child, running.pid);
        let _ = pid::remove_pid_file(&format!("php-{}", short));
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
        let _ = pid::remove_pid_file(&format!("php-{}", short));
        info!("[PHP-FPM {}] Stopped", short);
    }
}
