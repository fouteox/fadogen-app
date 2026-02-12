//! PHP-FPM/CGI process management.
//!
//! Handles starting, stopping, and monitoring PHP processes.
//! - Unix: php-fpm with config file
//! - Windows: php-cgi with -b flag

use super::config::ensure_configs;
use super::model::RunningFpm;
use super::repository as php_repo;
use crate::domain::services::{caddy, port_check, reverb};
use crate::domain::services::process::{graceful_stop, spawn_output_logger};
use crate::domain::settings::{model::DevMode, repository::get_dev_mode};
use crate::error::{AppError, Result};
use crate::infrastructure::{command::silent_cmd, paths, pid};
use log::{debug, error, info, warn};
use sqlx::SqlitePool;
use std::collections::HashMap;
use std::process::Stdio;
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

    if running_fpm.read().await.contains_key(&short) {
        debug!(
            "[PHP-{} {}] Already running, skipping",
            sapi.to_uppercase(),
            version
        );
        return Ok(());
    }

    let binary_path = paths::php_binary_path(version, sapi)?;
    if !binary_path.exists() {
        return Err(AppError::PhpNotFound(format!(
            "PHP {} not installed (binary not found at {})",
            version,
            binary_path.display()
        )));
    }

    let port = paths::php_fpm_port(version)?;
    if let Some(user) = port_check::check_port(port)? {
        warn!(
            "[PHP-{} {}] Port {} is already in use by {} (PID {})",
            sapi.to_uppercase(),
            version,
            user.port,
            user.process_name,
            user.pid
        );
        return Err(AppError::PortInUse {
            port: user.port,
            process_info: format!("{} (PID {})", user.process_name, user.pid),
        });
    }

    debug!(
        "[PHP-{} {}] Ensuring config files exist...",
        sapi.to_uppercase(),
        version
    );
    ensure_configs(version)?;

    let listen_address = paths::php_fpm_address(version)?;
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

    let mut cmd = silent_cmd(&binary_path);
    let config_dir = paths::php_config_dir(version)?;
    cmd.env("PHP_INI_SCAN_DIR", format!("{}/", config_dir.display()));

    #[cfg(windows)]
    {
        debug!("[PHP-CGI {}] Config: {}", version, config_dir.display());
        let config_dir_str = config_dir
            .to_str()
            .ok_or_else(|| AppError::Path("Non-UTF8 PHP config path".into()))?;
        cmd.args(["-b", &listen_address, "-c", config_dir_str]);
    }

    #[cfg(not(windows))]
    {
        let fpm_conf_path = config_dir.join("php-fpm.conf");
        debug!("[PHP-FPM {}] Config: {}", version, fpm_conf_path.display());
        let fpm_conf_str = fpm_conf_path
            .to_str()
            .ok_or_else(|| AppError::Path("Non-UTF8 PHP-FPM config path".into()))?;
        let config_dir_str = config_dir
            .to_str()
            .ok_or_else(|| AppError::Path("Non-UTF8 PHP config path".into()))?;
        cmd.args([
            "--nodaemonize",
            "--force-stderr",
            "--fpm-config",
            fpm_conf_str,
            "-c",
            config_dir_str,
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

    if let Some(stderr) = child.stderr.take() {
        let prefix = format!("[PHP-FPM {} stderr]", version);
        spawn_output_logger(stderr, &prefix, |line| {
            line.contains("error") || line.contains("ERROR") || line.contains("Fatal")
        });
    }

    {
        let mut fpm_map = running_fpm.write().await;
        fpm_map.insert(short, RunningFpm { child, pid: pid_num });
    }

    info!("[PHP-FPM {}] Started successfully", version);
    Ok(())
}

/// Stops PHP-FPM for a version.
pub async fn stop_fpm_internal(
    version: &str,
    running_fpm: Arc<RwLock<HashMap<String, RunningFpm>>>,
) -> Result<()> {
    let short = paths::version_short(version);

    let Some(mut running) = running_fpm.write().await.remove(&short) else {
        return Err(AppError::FpmNotRunning(version.to_string()));
    };

    info!("[PHP-FPM {}] Stopping PID {}...", version, running.pid);
    let version_owned = version.to_string();
    let _ = tokio::task::spawn_blocking(move || {
        graceful_stop(&mut running.child, running.pid);
        let _ = pid::remove_pid_file(&format!("php-{}", short));
    })
    .await;

    info!("[PHP-FPM {}] Stopped", version_owned);
    Ok(())
}

/// Stops all running PHP-FPM processes (for shutdown).
pub async fn stop_all_fpm_internal(running_fpm: Arc<RwLock<HashMap<String, RunningFpm>>>) {
    let fpm_entries: Vec<_> = running_fpm.write().await.drain().collect();

    let handles: Vec<_> = fpm_entries
        .into_iter()
        .map(|(short, mut running)| {
            tokio::task::spawn_blocking(move || {
                info!("[PHP-FPM {}] Stopping PID {}...", short, running.pid);
                graceful_stop(&mut running.child, running.pid);
                let _ = pid::remove_pid_file(&format!("php-{}", short));
                info!("[PHP-FPM {}] Stopped", short);
            })
        })
        .collect();

    for h in handles {
        let _ = h.await;
    }
}

/// Switches the default PHP version: updates DB/marker, starts FPM,
/// reconciles Caddy configs, and restarts Reverb if running.
pub async fn switch_default_version(
    app: tauri::AppHandle,
    pool: &SqlitePool,
    version: &str,
    running_fpm: Arc<RwLock<HashMap<String, RunningFpm>>>,
    caddy_running: &RwLock<Option<caddy::RunningCaddy>>,
    reverb_running: Arc<RwLock<Option<crate::domain::services::common::RunningSingleton>>>,
    reverb_logs: Arc<parking_lot::RwLock<std::collections::VecDeque<String>>>,
) -> Result<()> {
    php_repo::set_default_php_version(pool, version).await?;
    paths::set_default_php_marker(version)?;

    let short = paths::version_short(version);
    if !running_fpm.read().await.contains_key(&short) {
        start_fpm_internal(version, running_fpm).await?;
    }

    let mode = get_dev_mode(pool).await.unwrap_or_default();
    if mode == DevMode::Native {
        caddy::regenerate_main_caddyfile(pool).await;
        caddy::reconcile_all_projects_internal(pool).await?;
        caddy::reload_if_running(caddy_running).await?;
    }

    if reverb_running.read().await.is_some() {
        info!("[PHP] Restarting Reverb to use PHP {}", version);
        reverb::stop_reverb_internal(reverb_running.clone()).await;
        reverb::start_reverb_internal(app, pool, reverb_running, reverb_logs).await?;
    }

    Ok(())
}
