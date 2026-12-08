//! PHP-FPM/CGI process management.
//!
//! Handles starting, stopping, and monitoring PHP processes.
//! - Unix: php-fpm with config file
//! - Windows: php-cgi with -b flag

use super::config::ensure_configs;
use super::fpm_master;
use super::model::{DISPLAY_NAME, RunningFpm};
use crate::domain::services::core::port_check;
use crate::domain::services::core::process::{
    StartupStderr, graceful_stop, spawn_output_logger, wait_until_ready,
};
use crate::domain::services::error::{Result, ServiceError};
use crate::infra::error::InfraError;
use crate::infra::{command::silent_cmd, paths, pid};
use log::{debug, error, info, warn};
use std::collections::HashMap;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::RwLock;

/// FPM binds its FastCGI port within milliseconds; allow a small margin while
/// still failing fast (via `try_wait`) on a process that crashes at startup.
const FPM_READY_TIMEOUT: Duration = Duration::from_secs(5);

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
    if let Some(user) = port_check::check_port_async(port).await? {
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
                port_check::check_port_async(port)
                    .await?
                    .filter(|u| u.process_name.to_lowercase().contains("php"))
                    .map(|u| u.pid)
            };

            let Some(occupant_pid) = occupant else { break };

            // A worker holds the master's listening socket too, and the master
            // respawns a killed worker: kill the master behind the occupant.
            // Without a process table, the occupant itself is the target.
            let master_pid = tokio::task::spawn_blocking(move || {
                fpm_master::snapshot().map_or(occupant_pid, |table| {
                    fpm_master::resolve_master(&table, occupant_pid)
                })
            })
            .await
            .unwrap_or(occupant_pid);

            warn!(
                "[PHP-{} {}] Port {} occupied by orphan PHP process (PID {}), killing its master (PID {}) (attempt {})...",
                sapi_upper,
                version_str,
                port,
                occupant_pid,
                master_pid,
                attempt + 1
            );
            tokio::task::spawn_blocking(move || pid::kill_process(master_pid))
                .await
                .ok();
            port_check::wait_for_port_release(port, std::time::Duration::from_secs(2)).await;
            killed_any = true;
        }

        if killed_any && let Some(still) = port_check::check_port_async(port).await? {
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
    for (key, value) in paths::php_ini_env(&config_dir) {
        cmd.env(key, value);
    }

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

    // FPM/php-cgi log to stderr (`--force-stderr`); stdout is unused. Discard it
    // rather than pipe it, since an undrained stdout pipe could fill and block the
    // child once it hits the OS buffer limit.
    let mut child = cmd
        .stdout(Stdio::null())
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

    let startup_stderr = StartupStderr::default();
    if let Some(stderr) = child.stderr.take() {
        let prefix = format!("[PHP-FPM {} stderr]", version);
        spawn_output_logger(startup_stderr.tap(stderr), &prefix, |line| {
            line.contains("error") || line.contains("ERROR") || line.contains("Fatal")
        });
    }

    // Confirm FPM bound its port before recording it: fail fast on a startup
    // crash, and wait until *our* process holds the listening socket. The master
    // we spawned keeps the socket it created (its pre-forked workers merely share
    // the fd), so checking the whole holder set, not just one PID, recognizes a
    // healthy master without mistaking a worker for "not ours". Requiring our own
    // ownership also serializes a concurrent start of the same version: the loser
    // cannot bind, fails readiness here, and never races the slot below. An empty
    // holder set is a soft positive (socket listening, owner unnamed, our child
    // confirmed alive, port was free before spawn).
    let label = format!("PHP-FPM {}", version);
    if let Err(e) = wait_until_ready(
        &mut child,
        &label,
        &startup_stderr,
        FPM_READY_TIMEOUT,
        || port_check::is_listening_as(port, pid_num),
    )
    .await
    {
        graceful_stop(&mut child, pid_num);
        return Err(e);
    }

    {
        let mut fpm_map = running_fpm.write().await;
        // Defensive double-insert guard: readiness already keeps a losing
        // concurrent start out, but if one won the slot first, stand down (FPM
        // start is idempotent) and tear our redundant process down.
        if fpm_map.contains_key(&short) {
            drop(fpm_map);
            graceful_stop(&mut child, pid_num);
            return Ok(());
        }
        fpm_map.insert(
            short.clone(),
            RunningFpm {
                child,
                pid: pid_num,
            },
        );
    }

    // Write the PID file only after winning the slot, so a losing concurrent
    // start never clobbers the winner's PID file.
    if let Err(e) = pid::write_pid_file(&format!("php-{}", short), pid_num) {
        warn!("[PHP-FPM {}] Failed to write PID file: {}", version, e);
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
