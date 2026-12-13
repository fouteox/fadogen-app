//! Process management for datastore services.

use super::model::{RunningService, ServiceStatus, ServiceType, ServiceVersion};
use super::ports;
use crate::domain::services::core::port_check;
use crate::domain::services::core::process::{StartupStderr, graceful_stop, wait_until_ready};
use crate::domain::services::error::{Result, ServiceError};
use crate::domain::services::singleton::MAX_LOG_LINES;
use crate::infra::{command::silent_cmd, paths, pe, pid};
use crate::shared::constants::events;
use crate::shared::event_emitter::EventEmitter;
use crate::shared::events as typed_events;
use log::{debug, error, info};
use sqlx::SqlitePool;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::RwLock;

/// How long to wait for a datastore to bind its port before declaring its start
/// a failure. Generous enough for a cold start that has to replay redo/WAL after
/// an unclean shutdown (MariaDB/PostgreSQL crash recovery); an outright crash is
/// caught immediately via `try_wait`, so this only bites a process that stays
/// alive without ever listening.
const READY_TIMEOUT: Duration = Duration::from_secs(30);

/// Starts a service.
pub async fn start_service(
    emitter: &EventEmitter,
    pool: &SqlitePool,
    service: &ServiceVersion,
    running_services: Arc<RwLock<HashMap<String, RunningService>>>,
    service_logs: Arc<parking_lot::RwLock<HashMap<String, VecDeque<String>>>>,
) -> Result<()> {
    let id = &service.id;
    let service_type = service.service_type;
    let major = &service.major;
    let port = service.port;

    if running_services.read().await.contains_key(id) {
        return Err(ServiceError::AlreadyRunning(id.clone()));
    }

    info!(
        "[{} {}] Starting on port {}...",
        service_type.display_name(),
        major,
        port
    );

    let type_str = service_type.as_str();
    let binary_dir = paths::service_binary_dir(type_str, major)?;
    let primary_exe = binary_dir.join(service_type.primary_executable());

    if !primary_exe.exists() {
        return Err(ServiceError::NotFound(format!(
            "{} {} binary not found at {}",
            service_type.display_name(),
            major,
            primary_exe.display()
        )));
    }

    if let Some(conflict_id) = ports::find_port_conflict(pool, port, id).await? {
        return Err(ServiceError::PortInUse {
            port,
            process_info: format!("service {}", conflict_id),
        });
    }

    if let Some(port_user) = port_check::check_port(port)? {
        let pid_name = format!("{}-{}", type_str, major);

        let orphan_detection = detect_orphan_process(&port_user, &pid_name, type_str, major);

        if let Some(detection_method) = orphan_detection {
            info!(
                "[{} {}] Found orphan process (PID {}) via {}, killing...",
                service_type.display_name(),
                major,
                port_user.pid,
                detection_method
            );
            pid::kill_process(port_user.pid);
            let _ = pid::remove_pid_file(&pid_name);

            if let Some(still_using) = port_check::check_port(port)? {
                return Err(port_check::port_in_use(&still_using));
            }

            info!(
                "[{} {}] Orphan process killed, port {} is now free",
                service_type.display_name(),
                major,
                port
            );
        } else {
            return Err(port_check::port_in_use(&port_user));
        }
    }

    let data_dir = paths::service_data_dir(type_str, major)?;
    tokio::fs::create_dir_all(&data_dir).await?;

    let emulated = pe::runs_emulated(&binary_dir.join(service_type.primary_executable()));
    if emulated {
        info!(
            "[{} {}] x64 build running under emulation",
            service_type.display_name(),
            major
        );
    }
    let config = build_command(service_type, &binary_dir, &data_dir, port, emulated);

    let mut cmd = silent_cmd(&config.executable);
    cmd.args(&config.args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    for (key, value) in &config.env_vars {
        cmd.env(key, value);
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| ServiceError::InitFailed(format!("Failed to spawn {}: {}", id, e)))?;

    let process_pid = child.id();

    let event_name = events::datastore_log(id);
    let startup_stderr = StartupStderr::default();
    setup_log_streaming(
        emitter.clone(),
        &mut child,
        &startup_stderr,
        &event_name,
        id.clone(),
        service_logs,
        running_services.clone(),
    );

    // Confirm the service actually came up before recording it as running: fail
    // fast if it exits during startup, and wait until *our* process holds the
    // listening socket. Requiring our own ownership also serializes a concurrent
    // start of the same service: only the process that won the port bind ever
    // sees its own PID among the holders, so the loser fails readiness (its child
    // cannot bind and exits) and never reaches the insert below. An empty holder
    // set means the socket is listening but the OS would not name its owner, a
    // soft positive, since our child is confirmed alive and the port was free
    // before spawn.
    let label = format!("{} {}", service_type.display_name(), major);
    if let Err(e) = wait_until_ready(&mut child, &label, &startup_stderr, READY_TIMEOUT, || {
        port_check::is_listening_as(port, process_pid)
    })
    .await
    {
        graceful_stop(&mut child, process_pid);
        return Err(e);
    }

    {
        let mut running = running_services.write().await;
        // Defensive double-insert guard: readiness already keeps a losing
        // concurrent start out, but if one somehow recorded this service first,
        // tear our process down rather than overwrite (and leak) the winner.
        if running.contains_key(id) {
            drop(running);
            graceful_stop(&mut child, process_pid);
            return Err(ServiceError::AlreadyRunning(id.clone()));
        }
        running.insert(
            id.clone(),
            RunningService {
                child,
                pid: process_pid,
                service_type,
                major: major.clone(),
                port,
            },
        );
    }

    // Write the PID file only after winning the slot, so a losing concurrent
    // start never clobbers or deletes the winner's PID file.
    let pid_name = format!("{}-{}", type_str, major);
    if let Err(e) = pid::write_pid_file(&pid_name, process_pid) {
        error!(
            "[{} {}] Failed to write PID file: {}",
            service_type.display_name(),
            major,
            e
        );
    }

    info!(
        "[{} {}] Started successfully (PID {})",
        service_type.display_name(),
        major,
        process_pid
    );

    Ok(())
}

/// Stops a service.
pub async fn stop_service(
    id: &str,
    running_services: Arc<RwLock<HashMap<String, RunningService>>>,
) -> Result<()> {
    let service = {
        let mut running = running_services.write().await;
        running
            .remove(id)
            .ok_or_else(|| ServiceError::NotRunning(id.to_string()))?
    };

    let port = service.port;

    info!(
        "[{} {}] Stopping (PID {})...",
        service.service_type.display_name(),
        service.major,
        service.pid
    );

    // graceful_stop sends SIGTERM then spins a blocking sleep loop, so run it off
    // the async executor to avoid stalling a tokio worker for up to seconds.
    let mut child = service.child;
    let pid = service.pid;
    let _ = tokio::task::spawn_blocking(move || graceful_stop(&mut child, pid)).await;

    let pid_name = format!("{}-{}", service.service_type.as_str(), service.major);
    let _ = pid::remove_pid_file(&pid_name);

    port_check::wait_for_port_release(port, std::time::Duration::from_secs(5)).await;

    info!(
        "[{} {}] Stopped",
        service.service_type.display_name(),
        service.major
    );

    Ok(())
}

/// Stops all running services in parallel.
pub async fn stop_all_services(running_services: Arc<RwLock<HashMap<String, RunningService>>>) {
    let services: Vec<_> = {
        let mut running = running_services.write().await;
        running.drain().collect()
    };

    if services.is_empty() {
        return;
    }

    let stop_handles: Vec<_> = services
        .into_iter()
        .map(|(_id, mut service)| {
            tokio::task::spawn_blocking(move || {
                info!(
                    "[{} {}] Stopping (PID {})...",
                    service.service_type.display_name(),
                    service.major,
                    service.pid
                );

                graceful_stop(&mut service.child, service.pid);

                let pid_name = format!("{}-{}", service.service_type.as_str(), service.major);
                let _ = pid::remove_pid_file(&pid_name);

                info!(
                    "[{} {}] Stopped",
                    service.service_type.display_name(),
                    service.major
                );
                service.port
            })
        })
        .collect();

    let mut ports = Vec::with_capacity(stop_handles.len());
    for handle in stop_handles {
        if let Ok(port) = handle.await {
            ports.push(port);
        }
    }

    let port_handles: Vec<_> = ports
        .into_iter()
        .map(|port| {
            tokio::spawn(port_check::wait_for_port_release(
                port,
                std::time::Duration::from_secs(5),
            ))
        })
        .collect();

    for handle in port_handles {
        let _ = handle.await;
    }
}

/// Checks if a service is running.
pub async fn is_service_running(
    id: &str,
    running_services: Arc<RwLock<HashMap<String, RunningService>>>,
) -> bool {
    let running = running_services.read().await;
    running.contains_key(id)
}

/// Gets running service IDs.
pub async fn get_running_service_ids(
    running_services: Arc<RwLock<HashMap<String, RunningService>>>,
) -> Vec<String> {
    let running = running_services.read().await;
    running.keys().cloned().collect()
}

// ============================================================================
// COMMAND BUILDING
// ============================================================================

/// Command configuration: (executable, args, env_vars).
pub(super) struct CommandConfig {
    pub(super) executable: PathBuf,
    pub(super) args: Vec<String>,
    pub(super) env_vars: Vec<(String, String)>,
}

/// Arguments loading the modules the Redis bundle carries under
/// `lib/redis/modules`.
///
/// The list is read from the bundle rather than hardcoded: the bundle is the
/// only thing that knows what it ships. A bundle built before the modules
/// existed, and the Windows one built from a community port, simply have no
/// such directory and load nothing. Completeness of the set is the build's
/// responsibility, enforced in the recipe.
fn redis_module_args(binary_dir: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(binary_dir.join("lib/redis/modules")) else {
        return Vec::new();
    };

    let mut modules: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "so"))
        .collect();

    // Directory order is filesystem-dependent; sort so a bundle always yields
    // the same command line.
    modules.sort();

    modules
        .iter()
        .flat_map(|module| {
            [
                "--loadmodule".to_string(),
                module.to_string_lossy().into_owned(),
            ]
        })
        .collect()
}

/// Builds command arguments for a service type. `emulated` says the
/// executable runs under the x64 emulation of Windows on Arm64.
pub(super) fn build_command(
    service_type: ServiceType,
    binary_dir: &Path,
    data_dir: &Path,
    port: u16,
    emulated: bool,
) -> CommandConfig {
    let executable = binary_dir.join(service_type.primary_executable());
    let data_path = data_dir.to_string_lossy().to_string();

    let (args, env_vars) = match service_type {
        ServiceType::MariaDB | ServiceType::MySQL => {
            let mut args = vec![
                format!("--datadir={}", data_dir.display()),
                format!("--port={}", port),
                "--bind-address=127.0.0.1".to_string(),
            ];

            // Under emulation, MariaDB 11.8 and 12.3 abort at start on the
            // TLS key they generate, "Unable to get private key", while 10.11
            // and every native build start with TLS. The server listens on
            // the loopback alone, so it serves without TLS there.
            if emulated && matches!(service_type, ServiceType::MariaDB) {
                args.push("--skip-ssl".to_string());
            }

            // On Windows, --console forces error output to stderr instead of the error log file
            #[cfg(windows)]
            let args = {
                let mut a = args;
                a.push("--console".to_string());
                a
            };

            (args, vec![])
        }
        ServiceType::PostgreSQL => (
            vec![
                "-D".to_string(),
                data_path,
                "-p".to_string(),
                port.to_string(),
                "-h".to_string(),
                "127.0.0.1".to_string(),
            ],
            vec![("LC_ALL".to_string(), "C".to_string())],
        ),
        ServiceType::Redis | ServiceType::Valkey => {
            let mut args = vec![
                "--port".to_string(),
                port.to_string(),
                "--dir".to_string(),
                data_path,
                "--bind".to_string(),
                "127.0.0.1".to_string(),
            ];

            // Valkey ships no module of its own.
            if matches!(service_type, ServiceType::Redis) {
                args.extend(redis_module_args(binary_dir));
            }

            (args, vec![])
        }
    };

    CommandConfig {
        executable,
        args,
        env_vars,
    }
}

// ============================================================================
// LOG STREAMING
// ============================================================================

/// Sets up log streaming for a service process.
/// When the process terminates (stream closes), verifies the process is dead before emitting status change.
fn setup_log_streaming(
    emitter: EventEmitter,
    child: &mut std::process::Child,
    startup_stderr: &StartupStderr,
    event_name: &str,
    service_id: String,
    service_logs: Arc<parking_lot::RwLock<HashMap<String, VecDeque<String>>>>,
    running_services: Arc<RwLock<HashMap<String, RunningService>>>,
) {
    service_logs.write().entry(service_id.clone()).or_default();

    if let Some(stderr) = child.stderr.take() {
        let stderr = startup_stderr.tap(stderr);
        let emitter_clone = emitter.clone();
        let event_name = event_name.to_string();
        let id = service_id.clone();
        let logs = service_logs.clone();
        let rt_handle = tokio::runtime::Handle::current();

        std::thread::spawn(move || {
            use std::io::{BufRead, BufReader};

            for line in BufReader::new(stderr).lines().map_while(|r| r.ok()) {
                {
                    let mut logs = logs.write();
                    if let Some(buffer) = logs.get_mut(&id) {
                        if buffer.len() >= MAX_LOG_LINES {
                            buffer.pop_front();
                        }
                        buffer.push_back(line.clone());
                    }
                }
                emitter_clone.emit(&event_name, serde_json::Value::String(line));
            }

            handle_stream_closed(&emitter_clone, &id, running_services, rt_handle);
        });
    }

    if let Some(stdout) = child.stdout.take() {
        std::thread::spawn(move || {
            use std::io::{BufRead, BufReader};
            for line in BufReader::new(stdout).lines().map_while(|r| r.ok()) {
                info!("[{}] {}", service_id, line);
            }
        });
    }
}

/// Handles stderr stream closure by verifying process termination and cleaning up.
/// Uses `try_wait()` on the Child process for reliable termination detection,
/// avoiding PID reuse issues that can occur with PID polling.
fn handle_stream_closed(
    emitter: &EventEmitter,
    service_id: &str,
    running_services: Arc<RwLock<HashMap<String, RunningService>>>,
    rt_handle: tokio::runtime::Handle,
) {
    debug!(
        "[{}] stderr stream closed, checking process status via try_wait()...",
        service_id
    );

    let id = service_id.to_string();
    let emitter = emitter.clone();

    rt_handle.spawn(async move {
        // Small delay to let the process fully terminate if it's exiting
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;

        let mut services = running_services.write().await;

        let Some(service) = services.get_mut(&id) else {
            debug!(
                "[{}] service not found in running_services, already cleaned up",
                id
            );
            return;
        };

        // Use try_wait() - the reliable way to check if a child process has terminated
        let is_terminated = match service.child.try_wait() {
            Ok(Some(status)) => {
                debug!("[{}] process terminated with status: {:?}", id, status);
                true
            }
            Ok(None) => {
                debug!("[{}] process still running, stderr was redirected", id);
                false
            }
            Err(e) => {
                error!("[{}] try_wait() failed: {}, assuming terminated", id, e);
                true
            }
        };

        if is_terminated {
            services.remove(&id);
            drop(services); // Release lock before emitting

            emitter.emit_serialized(
                events::SERVICE_STATUS_CHANGED,
                &typed_events::ServiceStatusChanged {
                    service_id: id.clone(),
                    status: ServiceStatus::Stopped,
                },
            );
        }
    });
}

// ============================================================================
// ORPHAN DETECTION
// ============================================================================

/// Detects if a port user is an orphan process from a previous app session.
/// Returns the detection method if it's our orphan, None otherwise.
fn detect_orphan_process(
    port_user: &port_check::PortUser,
    pid_name: &str,
    service_type_str: &str,
    major: &str,
) -> Option<&'static str> {
    // Check via PID file match
    if pid::read_pid_file(pid_name).is_some_and(|stored_pid| stored_pid == port_user.pid) {
        return Some("PID file");
    }

    // Check via executable path (for cases where PID file is missing)
    if let Some(exe_path) = &port_user.exe_path
        && let Ok(our_binary_dir) = paths::service_binary_dir(service_type_str, major)
        && exe_path.starts_with(&our_binary_dir)
    {
        return Some("executable path");
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lays out a bundle carrying the given module files.
    fn bundle_with_modules(modules: &[&str]) -> tempfile::TempDir {
        let bundle = tempfile::tempdir().expect("temp dir");
        let dir = bundle.path().join("lib/redis/modules");
        std::fs::create_dir_all(&dir).expect("modules dir");

        for module in modules {
            std::fs::write(dir.join(module), b"").expect("module file");
        }
        bundle
    }

    #[test]
    fn redis_loads_the_modules_the_bundle_actually_carries() {
        let bundle = bundle_with_modules(&[
            "redisearch.so",
            "rejson.so",
            "redisbloom.so",
            "redistimeseries.so",
        ]);

        let config = build_command(
            ServiceType::Redis,
            bundle.path(),
            Path::new("/data/redis"),
            6379,
            false,
        );

        let loaded: Vec<&String> = config
            .args
            .iter()
            .zip(config.args.iter().skip(1))
            .filter(|(flag, _)| *flag == "--loadmodule")
            .map(|(_, path)| path)
            .collect();

        assert_eq!(loaded.len(), 4);
        for path in &loaded {
            assert!(
                std::path::Path::new(path).exists(),
                "{path} does not exist in the bundle"
            );
        }
    }

    #[test]
    fn redis_loads_the_modules_in_a_stable_order() {
        let bundle = bundle_with_modules(&["rejson.so", "redisearch.so"]);

        let first = build_command(
            ServiceType::Redis,
            bundle.path(),
            Path::new("/data"),
            6379,
            false,
        );
        let second = build_command(
            ServiceType::Redis,
            bundle.path(),
            Path::new("/data"),
            6379,
            false,
        );

        assert_eq!(first.args, second.args);
    }

    #[test]
    fn redis_ignores_anything_that_is_not_a_module() {
        let bundle = bundle_with_modules(&["redisearch.so", "README.md", "libfoo.dylib"]);

        let config = build_command(
            ServiceType::Redis,
            bundle.path(),
            Path::new("/data"),
            6379,
            false,
        );

        assert_eq!(
            config.args.iter().filter(|a| *a == "--loadmodule").count(),
            1
        );
    }

    #[test]
    fn a_bundle_without_a_module_directory_loads_none() {
        // Bundles published before the modules were built, and the Windows one,
        // carry no such directory. Nothing to load is not an error.
        let bundle = tempfile::tempdir().expect("temp dir");

        let config = build_command(
            ServiceType::Redis,
            bundle.path(),
            Path::new("/data"),
            6379,
            false,
        );

        assert!(!config.args.iter().any(|arg| arg == "--loadmodule"));
    }

    #[test]
    fn valkey_loads_no_module() {
        let config = build_command(
            ServiceType::Valkey,
            Path::new("/bundles/valkey/9"),
            Path::new("/data/valkey"),
            6379,
            false,
        );

        assert!(!config.args.iter().any(|arg| arg == "--loadmodule"));
    }
    #[test]
    fn mariadb_serves_without_tls_under_emulation_alone() {
        let flags = |service_type, emulated| {
            build_command(
                service_type,
                Path::new("/bundles/db"),
                Path::new("/data/db"),
                3306,
                emulated,
            )
            .args
        };

        assert!(flags(ServiceType::MariaDB, true).contains(&"--skip-ssl".to_string()));
        assert!(!flags(ServiceType::MariaDB, false).contains(&"--skip-ssl".to_string()));
        // MySQL starts with TLS under emulation.
        assert!(!flags(ServiceType::MySQL, true).contains(&"--skip-ssl".to_string()));
    }
}
