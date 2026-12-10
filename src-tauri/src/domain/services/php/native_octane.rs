//! The native Octane server of a project (ADR 0028).
//!
//! A project with Octane on, in the Native mode, is served by
//! `php artisan octane:start --server=frankenphp` on the host, under the
//! native `php` of its version and with the `frankenphp` of that version
//! first on the `PATH`. Octane starts `frankenphp run` itself, on the
//! Caddyfile Fadogen renders from the stub of the Octane the project
//! installed, which binds the server to the loopback. The pair of loopback
//! ports, the server's and the admin API's, is the project's for life.
//!
//! The server is supervised like the PHP-FPM of a version: its output goes
//! to the logs of the app, and a server that exits is shown with the last
//! lines it printed until a gesture starts it again. Nothing restarts it on
//! its own. Windows has no native Octane yet: its native PHP is not thread
//! safe, and no `frankenphp` is built for it.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::domain::services::error::{Result, ServiceError};

/// The Caddyfile stub of Octane, relative to the project root: the one
/// `octane:frankenphp` uses when no `--caddyfile` is given.
pub const OCTANE_STUB: &str = "vendor/laravel/octane/src/Commands/stubs/Caddyfile";

/// The line of the stub's global block after which the loopback bind goes.
const GLOBAL_OPTIONS: &str = "{$CADDY_GLOBAL_OPTIONS}";

/// The opening of the stub's global `frankenphp` block, where the extension
/// directory of the FrankenPHP goes.
const FRANKENPHP_BLOCK: &str = "frankenphp {";

/// Without `--https`, Octane names the site `http://:<port>`, every
/// interface: this global option keeps each listener of the server on the
/// loopback, IPv4 and IPv6. A host without an IPv6 loopback refuses the
/// bind of `[::1]`, and Caddy starts no listener whose addresses do not all
/// bind: there the option names IPv4 alone.
fn default_bind(ipv6_loopback: bool) -> &'static str {
    if ipv6_loopback {
        "default_bind 127.0.0.1 [::1]"
    } else {
        "default_bind 127.0.0.1"
    }
}

/// How many lines of its output a server keeps for its project page.
#[cfg_attr(windows, allow(dead_code))]
const OUTPUT_LINES: usize = 40;

/// What the project page shows of a project's native Octane server. Only
/// `Unsupported` and `Off` exist on Windows, which runs no native server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[cfg_attr(windows, allow(dead_code))]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum NativeOctaneState {
    /// No native Octane on this platform yet: Windows.
    Unsupported,
    /// The project runs no native Octane server: Octane off, or the
    /// project in the Container mode.
    Off,
    /// The project should run one, and none runs: never started at this
    /// launch, or its start was refused before anything ran.
    Stopped,
    /// A start is waiting for the server to listen.
    Starting,
    /// The server listens on its loopback port.
    Running { port: u16 },
    /// The server exited, with how and the last lines it printed.
    Exited { status: String, output: Vec<String> },
}

/// Renders the Caddyfile of a project's native Octane server from the stub
/// of its Octane: the loopback bind on the line after
/// `{$CADDY_GLOBAL_OPTIONS}`, and the extension directory of the
/// FrankenPHP as the first directive of the global `frankenphp` block. The
/// native php.ini of the version names the directory of the native PHP,
/// whose extensions are not thread safe, and an extension it loads, Xdebug
/// for one, must come from FrankenPHP's own. FrankenPHP hands each
/// `php_ini` value to PHP's ini scanner as it reads it, so the directory is
/// written as a quoted ini string, see [`super::config::ini_quoted`], inside
/// a backtick token, which Caddy reads literally. A stub without either line
/// is refused with the file it was read from.
pub fn render_caddyfile(
    stub: &str,
    stub_path: &Path,
    extension_dir: &Path,
    ipv6_loopback: bool,
) -> Result<String> {
    let unusable = || ServiceError::OctaneCaddyfileUnusable {
        path: stub_path.display().to_string(),
    };
    // A backtick token is read literally by Caddy, and only a backtick or a
    // line break could end it.
    if extension_dir.to_string_lossy().contains(['`', '\n', '\r']) {
        return Err(ServiceError::InvalidInput(format!(
            "the extension directory of FrankenPHP cannot be written in a Caddyfile: {}",
            extension_dir.display()
        )));
    }
    // The quoting also escapes each `$`, so no `{$NAME}` is left for Caddy,
    // which replaces those with the environment before it reads any token.
    let directory = super::config::ini_quoted(extension_dir);
    let mut rendered = String::with_capacity(stub.len() + 128);
    let (mut bound, mut extensions) = (false, false);
    for line in stub.split_inclusive('\n') {
        rendered.push_str(line);
        let content = line.trim();
        let indent = &line[..line.len() - line.trim_start().len()];
        if !bound && content == GLOBAL_OPTIONS {
            if !line.ends_with('\n') {
                rendered.push('\n');
            }
            rendered.push_str(&format!("{indent}{}\n", default_bind(ipv6_loopback)));
            bound = true;
        } else if bound && !extensions && content == FRANKENPHP_BLOCK {
            if !line.ends_with('\n') {
                rendered.push('\n');
            }
            rendered.push_str(&format!("{indent}\tphp_ini extension_dir `{directory}`\n"));
            extensions = true;
        }
    }
    if bound && extensions {
        Ok(rendered)
    } else {
        Err(unusable())
    }
}

/// Everything the start of a project's native Octane server needs, resolved
/// by the application layer. Windows compiles the same launch and never
/// starts a server, so what only the start reads goes unread there.
#[derive(Debug, Clone)]
#[cfg_attr(windows, allow(dead_code))]
pub struct OctaneLaunch {
    pub project_id: String,
    pub project_name: String,
    pub project_path: PathBuf,
    /// The native `php` CLI of the project's version, and its config
    /// directory, which the shim gives every native PHP of that version.
    pub php_binary: PathBuf,
    pub php_config_dir: PathBuf,
    /// The directory of the version's `frankenphp`, which Octane finds on
    /// the `PATH` before it would offer a download of its own.
    pub frankenphp_dir: PathBuf,
    /// The rendered Caddyfile, and the directory of the server's Caddy
    /// configuration and data.
    pub caddyfile: PathBuf,
    pub state_dir: PathBuf,
    pub port: u16,
    pub admin_port: u16,
    /// The directory of the app's runtimes: a FrankenPHP run from there on
    /// this project's Caddyfile that holds a port of the pair is a server an
    /// earlier launch left, see [`left_by_the_app`].
    pub bin_dir: PathBuf,
}

impl OctaneLaunch {
    /// The environment the server and the reloads of its workers run with:
    /// the native PHP's ini environment, the version's `frankenphp` first
    /// on the `PATH`, and the Caddy inside the server kept apart from the
    /// user's own, its autosaved configuration and its data under
    /// `state_dir`.
    pub fn environment(
        &self,
        inherited_path: Option<&OsStr>,
    ) -> Result<Vec<(&'static str, OsString)>> {
        let mut path = vec![self.frankenphp_dir.clone()];
        if let Some(inherited) = inherited_path {
            path.extend(std::env::split_paths(inherited));
        }
        let path = std::env::join_paths(path).map_err(|e| {
            ServiceError::InvalidInput(format!(
                "the FrankenPHP directory cannot join the PATH: {e}"
            ))
        })?;
        let mut environment = crate::infra::paths::php_ini_env(&self.php_config_dir);
        environment.push(("PATH", path));
        environment.push((
            "XDG_CONFIG_HOME",
            self.state_dir.join("config").into_os_string(),
        ));
        environment.push((
            "XDG_DATA_HOME",
            self.state_dir.join("data").into_os_string(),
        ));
        Ok(environment)
    }

    /// The arguments of `octane:start`: both ports always given, the admin
    /// port included, which Octane would otherwise default to 2019 for
    /// every project.
    #[cfg_attr(windows, allow(dead_code))]
    pub fn start_arguments(&self) -> Vec<OsString> {
        let mut caddyfile = OsString::from("--caddyfile=");
        caddyfile.push(&self.caddyfile);
        vec![
            "artisan".into(),
            "octane:start".into(),
            "--server=frankenphp".into(),
            "--host=127.0.0.1".into(),
            format!("--port={}", self.port).into(),
            format!("--admin-port={}", self.admin_port).into(),
            caddyfile,
        ]
    }

    /// The command that starts the server, in the project's tree.
    #[cfg_attr(windows, allow(dead_code))]
    pub fn start_command(&self, inherited_path: Option<&OsStr>) -> Result<std::process::Command> {
        let mut command =
            crate::infra::paths::php_command_at(&self.php_binary, &self.php_config_dir);
        command
            .current_dir(&self.project_path)
            .envs(self.environment(inherited_path)?)
            .args(self.start_arguments());
        Ok(command)
    }

    /// The command that reloads the server's workers gracefully, through
    /// the admin API the state file of Octane names, with the server's own
    /// environment.
    pub fn reload_command(
        &self,
        inherited_path: Option<&OsStr>,
    ) -> Result<tokio::process::Command> {
        let mut command = tokio::process::Command::from(crate::infra::paths::php_command_at(
            &self.php_binary,
            &self.php_config_dir,
        ));
        command
            .current_dir(&self.project_path)
            .envs(self.environment(inherited_path)?)
            .args(["artisan", "octane:reload", "--server=frankenphp"]);
        Ok(command)
    }
}

/// Reads the Octane stub of a project and writes the Caddyfile its server
/// runs on, see [`render_caddyfile`], bound to the IPv6 loopback where the
/// host has one.
pub fn write_caddyfile(project_path: &Path, extension_dir: &Path, target: &Path) -> Result<()> {
    let stub_path = project_path.join(OCTANE_STUB);
    let stub =
        std::fs::read_to_string(&stub_path).map_err(|_| ServiceError::OctaneCaddyfileUnusable {
            path: stub_path.display().to_string(),
        })?;
    let rendered = render_caddyfile(
        &stub,
        &stub_path,
        extension_dir,
        crate::domain::services::core::port_check::is_ipv6_loopback_bindable(),
    )?;
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(crate::infra::error::InfraError::Io)?;
    }
    std::fs::write(target, rendered).map_err(crate::infra::error::InfraError::Io)?;
    Ok(())
}

/// Whether the program holding a port of a project's pair is the server an
/// earlier launch of the app left for that project: a FrankenPHP whose
/// executable lives under `bin_dir`, the app's runtimes, and whose
/// `arguments` run the project's own `caddyfile`, which Octane passes with
/// `-c` once resolved. Any other holder keeps its port and refuses the
/// start: a PHP the user runs through the shim of the app included, though
/// it runs from `bin_dir` too.
#[cfg_attr(windows, allow(dead_code))]
pub(crate) fn left_by_the_app(
    user: &crate::domain::services::core::port_check::PortUser,
    arguments: &[OsString],
    bin_dir: &Path,
    caddyfile: &Path,
) -> bool {
    let frankenphp = user.process_name.to_lowercase().contains("frankenphp");
    // A replaced binary still runs from where it was, which Linux reads
    // with a ` (deleted)` suffix on its last component only.
    let owned = user.exe_path.as_deref().is_some_and(|exe| {
        exe.starts_with(bin_dir)
            || std::fs::canonicalize(bin_dir).is_ok_and(|bin_dir| exe.starts_with(bin_dir))
    });
    let resolved = std::fs::canonicalize(caddyfile).ok();
    let runs_caddyfile = arguments.windows(2).any(|pair| {
        pair[0] == "-c"
            && (Path::new(&pair[1]) == caddyfile
                || resolved.as_deref() == Some(Path::new(&pair[1])))
    });
    user.pid != 0 && frankenphp && owned && runs_caddyfile
}

/// The project whose server a process is, when an app killed without its
/// shutdown left it running for a project the app no longer knows: a
/// FrankenPHP whose executable lives under `bin_dir`, running with `-c` a
/// Caddyfile of a project directory under `state_root`, the directories of
/// the native servers, whose name is the id of a project absent from
/// `projects`. No row holds a pair to free such a server from.
pub fn orphan_server_project(
    name: &OsStr,
    exe: Option<&Path>,
    arguments: &[OsString],
    bin_dir: &Path,
    state_root: &Path,
    projects: &std::collections::HashSet<String>,
) -> Option<String> {
    if !name.to_string_lossy().to_lowercase().contains("frankenphp") {
        return None;
    }
    let resolved_bin = std::fs::canonicalize(bin_dir).ok();
    let owned = exe.is_some_and(|exe| {
        exe.starts_with(bin_dir)
            || resolved_bin
                .as_deref()
                .is_some_and(|bin| exe.starts_with(bin))
    });
    if !owned {
        return None;
    }
    let resolved_root = std::fs::canonicalize(state_root).ok();
    arguments.windows(2).find_map(|pair| {
        if pair[0] != "-c" {
            return None;
        }
        let directory = Path::new(&pair[1]).parent()?;
        let root = directory.parent()?;
        let id = directory.file_name()?.to_str()?;
        let under_root = root == state_root || resolved_root.as_deref() == Some(root);
        (under_root && !projects.contains(id)).then(|| id.to_string())
    })
}

/// Kills every server [`orphan_server_project`] names among the running
/// processes, and returns the projects they served. Blocking: it reads
/// every process and waits for each kill.
pub fn stop_orphan_servers(
    bin_dir: &Path,
    state_root: &Path,
    projects: &std::collections::HashSet<String>,
) -> Vec<String> {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let Ok(mut sys) = System::new() else {
        return Vec::new();
    };
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing()
            .with_cmd(UpdateKind::Always)
            .with_exe(UpdateKind::Always),
    );
    let mut stopped = Vec::new();
    for (pid, process) in sys.processes() {
        if let Some(project) = orphan_server_project(
            process.name(),
            process.exe(),
            process.cmd(),
            bin_dir,
            state_root,
            projects,
        ) {
            log::warn!(
                "[Octane] A server of the deleted project {project} outlived the app (PID {pid}): killing it"
            );
            crate::infra::pid::kill_process(pid.as_u32());
            stopped.push(project);
        }
    }
    stopped
}

#[cfg(unix)]
pub use supervision::NativeOctaneServers;
#[cfg(windows)]
pub use unsupported::NativeOctaneServers;

/// Windows runs no native Octane yet (ADR 0028): its native PHP is not
/// thread safe, and no `frankenphp` is built for it. The supervision keeps
/// its shape there, with nothing to supervise.
#[cfg(windows)]
mod unsupported {
    use super::{NativeOctaneState, OctaneLaunch};
    use crate::domain::services::error::{Result, ServiceError};

    #[derive(Clone, Default)]
    pub struct NativeOctaneServers;

    impl NativeOctaneServers {
        pub fn state(&self, _project_id: &str) -> NativeOctaneState {
            NativeOctaneState::Unsupported
        }

        pub async fn start(&self, _launch: OctaneLaunch) -> Result<()> {
            Err(ServiceError::FrankenphpUnavailable)
        }

        pub async fn stop(&self, _project_id: &str) {}

        pub async fn stop_and_free(
            &self,
            _project_id: &str,
            _ports: &[u16],
            _bin_dir: &std::path::Path,
            _caddyfile: &std::path::Path,
        ) {
        }

        pub async fn stop_all(&self) {}

        pub fn project_ids(&self) -> Vec<String> {
            Vec::new()
        }
    }
}

#[cfg(unix)]
mod supervision {
    use std::collections::{HashMap, VecDeque};
    use std::io::{BufRead, BufReader, Read};
    use std::process::{Child, Stdio};
    use std::sync::Arc;
    use std::time::Duration;

    use super::{NativeOctaneState, OUTPUT_LINES, OctaneLaunch};
    use crate::domain::services::core::port_check;
    use crate::domain::services::error::{Result, ServiceError};
    use crate::infra::error::InfraError;

    /// How long a server is given to listen on both its ports: Octane boots
    /// the application, then FrankenPHP its workers.
    const READY_TIMEOUT: Duration = Duration::from_secs(60);

    /// How long a stopping server is given to exit before it is killed.
    const STOP_TIMEOUT: Duration = Duration::from_secs(10);

    /// How long the readers of a server that did not start are given to
    /// reach the end of its output: a process that left its group could
    /// keep a pipe open.
    const READERS_TIMEOUT: Duration = Duration::from_secs(2);

    type Output = Arc<parking_lot::Mutex<VecDeque<String>>>;

    /// One project's server, as the supervision knows it.
    enum Record {
        Starting,
        Running {
            child: Child,
            pid: u32,
            port: u16,
            output: Output,
        },
        /// The last lines stay shared with the readers: a line the server
        /// printed before it exited can reach them after the exit was seen.
        Exited {
            status: String,
            output: Output,
        },
    }

    /// The native Octane servers of the projects, keyed by project id. The
    /// gestures, a start or a stop, run one at a time; reading the state of
    /// a server waits for none of them.
    #[derive(Clone, Default)]
    pub struct NativeOctaneServers {
        gestures: Arc<tokio::sync::Mutex<()>>,
        records: Arc<parking_lot::Mutex<HashMap<String, Record>>>,
    }

    impl NativeOctaneServers {
        /// The state of a project's server. A running one that has exited
        /// since the last read becomes exited here, its process group
        /// killed so that no FrankenPHP outlives the `php` that started it.
        pub fn state(&self, project_id: &str) -> NativeOctaneState {
            let mut records = self.records.lock();
            let Some(record) = records.get_mut(project_id) else {
                return NativeOctaneState::Stopped;
            };
            let exited = match record {
                Record::Running {
                    child, pid, output, ..
                } => child.try_wait().ok().flatten().map(|status| {
                    signal_group(*pid, libc::SIGKILL);
                    Record::Exited {
                        status: status.to_string(),
                        output: output.clone(),
                    }
                }),
                _ => None,
            };
            if let Some(exited) = exited {
                *record = exited;
            }
            match record {
                Record::Starting => NativeOctaneState::Starting,
                Record::Running { port, .. } => NativeOctaneState::Running { port: *port },
                Record::Exited { status, output } => NativeOctaneState::Exited {
                    status: status.clone(),
                    output: output.lock().iter().cloned().collect(),
                },
            }
        }

        /// Whether the project's server runs, a start in progress included.
        fn is_running(&self, project_id: &str) -> bool {
            matches!(
                self.state(project_id),
                NativeOctaneState::Starting | NativeOctaneState::Running { .. }
            )
        }

        /// Starts the project's server and waits until it listens on both
        /// its ports. A server that already runs is left as it is. A port
        /// held by a FrankenPHP of the app's runtimes running this project's
        /// Caddyfile is freed first: it is a server of this project that
        /// outlived an app killed without its shutdown, see
        /// [`super::left_by_the_app`].
        pub async fn start(&self, launch: OctaneLaunch) -> Result<()> {
            let _gesture = self.gestures.lock().await;
            if self.is_running(&launch.project_id) {
                return Ok(());
            }
            for port in [launch.port, launch.admin_port] {
                free_port(port, &launch.bin_dir, &launch.caddyfile).await?;
            }
            let mut command = launch.start_command(std::env::var_os("PATH").as_deref())?;
            {
                use std::os::unix::process::CommandExt;
                // Its own process group: a stop reaches the FrankenPHP that
                // Octane starts as well as the `php` that started it.
                command.process_group(0);
            }
            let mut child = command
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(InfraError::Io)?;
            let pid = child.id();
            log::info!(
                "[Octane {}] Started with PID {pid} on port {}",
                launch.project_name,
                launch.port
            );
            let output: Output = Arc::default();
            let prefix = format!("[Octane {}]", launch.project_name);
            let mut readers = Vec::new();
            if let Some(stdout) = child.stdout.take() {
                readers.push(collect_output(stdout, prefix.clone(), output.clone()));
            }
            if let Some(stderr) = child.stderr.take() {
                readers.push(collect_output(stderr, prefix, output.clone()));
            }
            self.records
                .lock()
                .insert(launch.project_id.clone(), Record::Starting);
            match wait_ready(&mut child, &launch).await {
                Ok(()) => {
                    self.records.lock().insert(
                        launch.project_id.clone(),
                        Record::Running {
                            child,
                            pid,
                            port: launch.port,
                            output,
                        },
                    );
                    Ok(())
                }
                Err(detail) => {
                    let status = tokio::task::spawn_blocking(move || stop_group(child, pid))
                        .await
                        .unwrap_or_else(|_| "stopped".into());
                    // The readers end with the group: what it printed last is
                    // in once they reached the end of its pipes.
                    let deadline = std::time::Instant::now() + READERS_TIMEOUT;
                    while std::time::Instant::now() < deadline
                        && !readers.iter().all(std::thread::JoinHandle::is_finished)
                    {
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                    let lines: Vec<String> = output.lock().iter().cloned().collect();
                    self.records.lock().insert(
                        launch.project_id.clone(),
                        Record::Exited {
                            status,
                            output: output.clone(),
                        },
                    );
                    let tail = lines
                        .iter()
                        .rev()
                        .take(5)
                        .rev()
                        .cloned()
                        .collect::<Vec<_>>()
                        .join("\n");
                    Err(ServiceError::NativeOctaneFailed {
                        name: launch.project_name,
                        detail: if tail.is_empty() {
                            detail
                        } else {
                            format!("{detail}\n{tail}")
                        },
                    })
                }
            }
        }

        /// Stops the project's server and forgets it, an exited one
        /// included. Stopping nothing is nothing.
        pub async fn stop(&self, project_id: &str) {
            let _gesture = self.gestures.lock().await;
            self.stop_locked(project_id).await;
        }

        /// Stops the project's server, then frees `ports`, the project's
        /// pair, from a server an app killed without its shutdown left
        /// behind: a FrankenPHP of the app's runtimes under `bin_dir` running
        /// `caddyfile`, the project's own, still holding one is killed, and
        /// any other program holding one is left alone. A project whose server must not run
        /// goes through here, so a leftover cannot keep serving beside its
        /// pod.
        pub async fn stop_and_free(
            &self,
            project_id: &str,
            ports: &[u16],
            bin_dir: &std::path::Path,
            caddyfile: &std::path::Path,
        ) {
            let _gesture = self.gestures.lock().await;
            self.stop_locked(project_id).await;
            for &port in ports {
                if let Err(e) = free_port(port, bin_dir, caddyfile).await {
                    log::warn!("[Octane] Port {port} of {project_id} not freed: {e}");
                }
            }
        }

        async fn stop_locked(&self, project_id: &str) {
            let record = self.records.lock().remove(project_id);
            if let Some(Record::Running { child, pid, .. }) = record {
                log::info!("[Octane] Stopping the server of {project_id} (PID {pid})");
                let _ = tokio::task::spawn_blocking(move || stop_group(child, pid)).await;
            }
        }

        /// Stops every server, for the app's shutdown.
        pub async fn stop_all(&self) {
            let _gesture = self.gestures.lock().await;
            let records: Vec<Record> = self
                .records
                .lock()
                .drain()
                .map(|(_, record)| record)
                .collect();
            let stops: Vec<_> = records
                .into_iter()
                .filter_map(|record| match record {
                    Record::Running { child, pid, .. } => {
                        Some(tokio::task::spawn_blocking(move || stop_group(child, pid)))
                    }
                    _ => None,
                })
                .collect();
            for stop in stops {
                let _ = stop.await;
            }
        }

        /// The ids of the projects whose server the supervision knows.
        pub fn project_ids(&self) -> Vec<String> {
            self.records.lock().keys().cloned().collect()
        }
    }

    /// Waits until both ports listen while the child lives, each held by a
    /// process of the server's group: the FrankenPHP that Octane starts, not
    /// a program that took a port between its freeing and the spawn. A
    /// listener whose holder the OS does not name counts, as in
    /// [`port_check::is_listening_as`].
    async fn wait_ready(
        child: &mut Child,
        launch: &OctaneLaunch,
    ) -> std::result::Result<(), String> {
        let start = std::time::Instant::now();
        let group = child.id();
        loop {
            match child.try_wait() {
                Ok(Some(status)) => return Err(format!("it exited ({status})")),
                Ok(None) => {}
                Err(e) => return Err(format!("it could not be watched: {e}")),
            }
            let listening = |port: u16| {
                port_check::listening_socket_pids(port).is_ok_and(|pids| {
                    pids.is_some_and(|pids| {
                        pids.is_empty() || pids.iter().any(|&pid| in_group(pid, group))
                    })
                })
            };
            if listening(launch.port) && listening(launch.admin_port) {
                return Ok(());
            }
            if start.elapsed() >= READY_TIMEOUT {
                return Err(format!(
                    "it did not listen on ports {} and {} within {} seconds",
                    launch.port,
                    launch.admin_port,
                    READY_TIMEOUT.as_secs()
                ));
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }

    /// The arguments the process `pid` was started with, empty when the OS
    /// does not give them.
    fn process_arguments(pid: u32) -> Vec<std::ffi::OsString> {
        use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
        let Ok(mut sys) = System::new() else {
            return Vec::new();
        };
        sys.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[Pid::from_u32(pid)]),
            true,
            ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always),
        );
        sys.process(Pid::from_u32(pid))
            .map(|process| process.cmd().to_vec())
            .unwrap_or_default()
    }

    /// Whether the process `pid` belongs to the process group `group`.
    fn in_group(pid: u32, group: u32) -> bool {
        let Ok(pid) = libc::pid_t::try_from(pid) else {
            return false;
        };
        // SAFETY: getpgid only reads the group of a process; one that no
        // longer exists answers -1.
        let pgid = unsafe { libc::getpgid(pid) };
        u32::try_from(pgid).is_ok_and(|pgid| pgid == group)
    }

    /// Frees a port of the pair from a server of a previous launch, or
    /// refuses with what holds it.
    async fn free_port(
        port: u16,
        bin_dir: &std::path::Path,
        caddyfile: &std::path::Path,
    ) -> Result<()> {
        let Some(user) = port_check::check_port_async(port).await? else {
            return Ok(());
        };
        let pid = user.pid;
        let arguments = tokio::task::spawn_blocking(move || process_arguments(pid))
            .await
            .unwrap_or_default();
        if !super::left_by_the_app(&user, &arguments, bin_dir, caddyfile) {
            return Err(port_check::port_in_use(&user));
        }
        log::warn!(
            "[Octane] Port {port} held by {} (PID {}), left by a previous launch: killing it",
            user.process_name,
            user.pid
        );
        tokio::task::spawn_blocking(move || crate::infra::pid::kill_process(pid))
            .await
            .ok();
        port_check::wait_for_port_release(port, Duration::from_secs(3)).await;
        match port_check::check_port_async(port).await? {
            Some(still) => Err(port_check::port_in_use(&still)),
            None => Ok(()),
        }
    }

    /// Copies the lines of a stream into the app's logs and into the
    /// server's last lines, until the stream ends.
    fn collect_output<R: Read + Send + 'static>(
        stream: R,
        prefix: String,
        output: Output,
    ) -> std::thread::JoinHandle<()> {
        std::thread::spawn(move || {
            for line in BufReader::new(stream)
                .lines()
                .map_while(std::result::Result::ok)
            {
                log::info!("{prefix} {line}");
                let mut lines = output.lock();
                if lines.len() >= OUTPUT_LINES {
                    lines.pop_front();
                }
                lines.push_back(line);
            }
        })
    }

    /// Sends `signal` to the process group `pgid`, the group a server's
    /// `php` leads.
    fn signal_group(pgid: u32, signal: libc::c_int) {
        if let Ok(pgid) = libc::pid_t::try_from(pgid) {
            // SAFETY: killpg only delivers a signal; a group that no longer
            // exists answers ESRCH.
            unsafe {
                libc::killpg(pgid, signal);
            }
        }
    }

    /// Whether a process of the group `pgid` still runs. On Linux a member
    /// that exited stays a zombie until its new parent reaps it, which some
    /// container inits never do: only a member in another state counts.
    #[cfg(target_os = "linux")]
    fn group_runs(pgid: u32) -> bool {
        let Ok(entries) = std::fs::read_dir("/proc") else {
            return group_exists(pgid);
        };
        entries.flatten().any(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.bytes().all(|byte| byte.is_ascii_digit()))
                && std::fs::read_to_string(entry.path().join("stat"))
                    .is_ok_and(|stat| runs_in_group(&stat, pgid))
        })
    }

    /// Whether a `/proc/<pid>/stat` line is that of a process of the group
    /// `pgid` that is neither a zombie nor dead. The command name can hold
    /// spaces and parentheses: the fields read come after its last `)`, the
    /// state first, then the parent and the group.
    #[cfg(target_os = "linux")]
    pub(super) fn runs_in_group(stat: &str, pgid: u32) -> bool {
        let Some((_, fields)) = stat.rsplit_once(')') else {
            return false;
        };
        let mut fields = fields.split_whitespace();
        let state = fields.next();
        let group = fields.nth(1).and_then(|group| group.parse::<u32>().ok());
        !matches!(state, None | Some("Z" | "X" | "x")) && group == Some(pgid)
    }

    #[cfg(not(target_os = "linux"))]
    fn group_runs(pgid: u32) -> bool {
        group_exists(pgid)
    }

    /// Whether the group `pgid` has a process, as `killpg` without a signal
    /// answers it.
    fn group_exists(pgid: u32) -> bool {
        // SAFETY: signal 0 delivers nothing; a group without any process
        // answers ESRCH.
        libc::pid_t::try_from(pgid).is_ok_and(|pgid| unsafe { libc::killpg(pgid, 0) } == 0)
    }

    /// Stops a server's process group: SIGTERM, which Octane answers by
    /// stopping FrankenPHP, then SIGKILL to whatever remains once the
    /// group has exited or the timeout passed. The `php` can exit before
    /// the FrankenPHP that drains its requests, so the group is waited for
    /// past it. Returns how the `php` ended.
    fn stop_group(mut child: Child, pid: u32) -> String {
        signal_group(pid, libc::SIGTERM);
        let deadline = std::time::Instant::now() + STOP_TIMEOUT;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(100));
                }
                _ => break None,
            }
        };
        while status.is_some() && std::time::Instant::now() < deadline && group_runs(pid) {
            std::thread::sleep(Duration::from_millis(100));
        }
        signal_group(pid, libc::SIGKILL);
        let status = status.or_else(|| child.wait().ok());
        status.map_or_else(|| "stopped".into(), |status| status.to_string())
    }
}

#[cfg(test)]
#[path = "native_octane_tests.rs"]
mod tests;
