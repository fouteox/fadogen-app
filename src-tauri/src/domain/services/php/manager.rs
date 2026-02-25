//! PHP-FPM/CGI process management.
//!
//! Handles starting, stopping, and monitoring PHP processes.
//! - Unix: php-fpm with config file
//! - Windows: php-cgi with -b flag

use super::config::ensure_configs;
use super::model::{DISPLAY_NAME, RunningFpm};
use crate::domain::services::core::port_check;
use crate::domain::services::core::process::{graceful_stop, spawn_output_logger};
use crate::domain::services::error::{Result, ServiceError};
use crate::infra::error::InfraError;
use crate::infra::{command::silent_cmd, paths, pid};
use log::{debug, error, info, warn};
use std::collections::HashMap;
use std::process::Stdio;
use std::sync::Arc;
use tokio::sync::RwLock;

/// Checks if a PHP version is installed (binary exists).
pub fn is_version_installed(version: &str) -> bool {
    match paths::php_binary_path(version, paths::php_sapi_type()) {
        Ok(binary_path) => binary_path.exists(),
        Err(_) => false,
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
        debug!(
            "[PHP-{} {}] Binary not found at {}",
            sapi.to_uppercase(),
            version,
            binary_path.display()
        );
        return Err(ServiceError::VersionNotFound {
            service: DISPLAY_NAME,
            version: version.to_string(),
        });
    }

    let port = super::service::fpm_port(version)?;
    if let Some(user) = port_check::check_port(port)? {
        if !user.process_name.to_lowercase().contains("php") {
            warn!(
                "[PHP-{} {}] Port {} is already in use by {} (PID {})",
                sapi.to_uppercase(),
                version,
                user.port,
                user.process_name,
                user.pid
            );
            return Err(ServiceError::PortInUse {
                port: user.port,
                process_info: format!("{} (PID {})", user.process_name, user.pid),
            });
        }

        // Kill orphan PHP processes (master + potential surviving workers)
        let sapi_upper = sapi.to_uppercase();
        let version_str = version.to_string();
        let mut killed_any = false;
        for attempt in 0..3 {
            let occupant = if attempt == 0 {
                Some(user.pid)
            } else {
                port_check::check_port(port)?
                    .filter(|u| u.process_name.to_lowercase().contains("php"))
                    .map(|u| u.pid)
            };

            let Some(occupant_pid) = occupant else { break };

            warn!(
                "[PHP-{} {}] Port {} occupied by orphan PHP process (PID {}), killing (attempt {})...",
                sapi_upper,
                version_str,
                port,
                occupant_pid,
                attempt + 1
            );
            let pid_to_kill = occupant_pid;
            tokio::task::spawn_blocking(move || pid::kill_process(pid_to_kill))
                .await
                .ok();
            port_check::wait_for_port_release(port, std::time::Duration::from_secs(2)).await;
            killed_any = true;
        }

        if killed_any && let Some(still) = port_check::check_port(port)? {
            return Err(ServiceError::PortInUse {
                port: still.port,
                process_info: format!("{} (PID {})", still.process_name, still.pid),
            });
        }
    }

    debug!(
        "[PHP-{} {}] Ensuring config files exist...",
        sapi.to_uppercase(),
        version
    );
    ensure_configs(version)?;

    let listen_address = super::service::fpm_address(version)?;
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
            .ok_or_else(|| InfraError::Path("Non-UTF8 PHP config path".into()))?;
        cmd.args(["-b", &listen_address, "-c", config_dir_str]);
    }

    #[cfg(not(windows))]
    {
        let fpm_conf_path = config_dir.join("php-fpm.conf");
        debug!("[PHP-FPM {}] Config: {}", version, fpm_conf_path.display());
        let fpm_conf_str = fpm_conf_path
            .to_str()
            .ok_or_else(|| InfraError::Path("Non-UTF8 PHP-FPM config path".into()))?;
        let config_dir_str = config_dir
            .to_str()
            .ok_or_else(|| InfraError::Path("Non-UTF8 PHP config path".into()))?;
        cmd.args([
            "--nodaemonize",
            "--force-stderr",
            "--fpm-config",
            fpm_conf_str,
            "-c",
            config_dir_str,
        ]);
    }

    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            error!(
                "[PHP-{} {}] Spawn failed: {}",
                sapi.to_uppercase(),
                version,
                e
            );
            InfraError::Io(e)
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
        fpm_map.insert(
            short,
            RunningFpm {
                child,
                pid: pid_num,
            },
        );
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
        return Err(ServiceError::NotRunning(format!("PHP-FPM {}", version)));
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
