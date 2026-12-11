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
//! its own. Its processes are held together, the `php` and the FrankenPHP it
//! starts: a process group on macOS and Linux, a job object on Windows.
//!
//! PHP for Windows has no pcntl, and Octane's start commands subscribe to
//! signals that only pcntl defines: there `octane:start` runs through a
//! launcher that registers them without, see [`LAUNCHER_SOURCE`], and a
//! stop asks the admin API of the server, as `octane:stop` does.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::domain::services::error::{Result, ServiceError};
use crate::infra::error::InfraError;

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
const OUTPUT_LINES: usize = 40;

/// The file name of the launcher in the state directory of a server.
const LAUNCHER: &str = "octane-start.php";

/// The script `octane:start` runs through on Windows, in place of
/// `artisan`: it registers Octane's start commands again without the
/// signals they subscribe to, constants that PHP for Windows does not
/// define, then runs the command line it was given.
pub const LAUNCHER_SOURCE: &str = include_str!("octane_start.php");

/// What the project page shows of a project's native Octane server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum NativeOctaneState {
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
/// by the application layer.
#[derive(Debug, Clone)]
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
    /// configuration and data, which holds its launcher on Windows.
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
    /// every project. The command runs through `artisan`, or through the
    /// launcher on Windows, see [`LAUNCHER_SOURCE`].
    pub fn start_arguments(&self) -> Vec<OsString> {
        let mut caddyfile = OsString::from("--caddyfile=");
        caddyfile.push(&self.caddyfile);
        let entry = if cfg!(windows) {
            self.launcher().into_os_string()
        } else {
            "artisan".into()
        };
        vec![
            entry,
            "octane:start".into(),
            "--server=frankenphp".into(),
            "--host=127.0.0.1".into(),
            format!("--port={}", self.port).into(),
            format!("--admin-port={}", self.admin_port).into(),
            caddyfile,
        ]
    }

    /// Where the launcher of the server is written, in its state directory.
    pub fn launcher(&self) -> PathBuf {
        self.state_dir.join(LAUNCHER)
    }

    /// Writes the launcher that `octane:start` runs through on Windows.
    pub fn write_launcher(&self) -> Result<()> {
        std::fs::create_dir_all(&self.state_dir).map_err(InfraError::Io)?;
        std::fs::write(self.launcher(), LAUNCHER_SOURCE).map_err(InfraError::Io)?;
        Ok(())
    }

    /// The command that starts the server, in the project's tree.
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
        std::fs::create_dir_all(parent).map_err(InfraError::Io)?;
    }
    std::fs::write(target, rendered).map_err(InfraError::Io)?;
    Ok(())
}

/// Whether the program holding a port of a project's pair is the server an
/// earlier launch of the app left for that project: a FrankenPHP whose
/// executable lives under `bin_dir`, the app's runtimes, and whose
/// `arguments` run the project's own `caddyfile`, which Octane passes with
/// `-c` once resolved. Any other holder keeps its port and refuses the
/// start: a PHP the user runs through the shim of the app included, though
/// it runs from `bin_dir` too.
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

pub use supervision::NativeOctaneServers;

mod supervision {
    use std::collections::{HashMap, VecDeque};
    use std::io::{BufRead, BufReader, Read};
    use std::process::{Child, Stdio};
    use std::sync::Arc;
    use std::time::Duration;

    use super::group::Group;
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
            group: Group,
            port: u16,
            admin_port: u16,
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
        /// since the last read becomes exited here, its other processes
        /// killed so that no FrankenPHP outlives the `php` that started it.
        pub fn state(&self, project_id: &str) -> NativeOctaneState {
            let mut records = self.records.lock();
            let Some(record) = records.get_mut(project_id) else {
                return NativeOctaneState::Stopped;
            };
            let exited = match record {
                Record::Running {
                    child,
                    group,
                    output,
                    ..
                } => child.try_wait().ok().flatten().map(|status| {
                    group.kill();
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
            if cfg!(windows) {
                launch.write_launcher()?;
            }
            let mut command = launch.start_command(std::env::var_os("PATH").as_deref())?;
            command
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            let (mut child, group) = Group::spawn(&mut command).map_err(InfraError::Io)?;
            log::info!(
                "[Octane {}] Started with PID {} on port {}",
                launch.project_name,
                child.id(),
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
            match wait_ready(&mut child, &group, &launch).await {
                Ok(()) => {
                    self.records.lock().insert(
                        launch.project_id.clone(),
                        Record::Running {
                            child,
                            group,
                            port: launch.port,
                            admin_port: launch.admin_port,
                            output,
                        },
                    );
                    Ok(())
                }
                Err(detail) => {
                    let status = stop_server(child, group, launch.admin_port).await;
                    // The readers end with the server: what it printed last
                    // is in once they reached the end of its pipes.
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
            if let Some(Record::Running {
                child,
                group,
                admin_port,
                ..
            }) = record
            {
                log::info!(
                    "[Octane] Stopping the server of {project_id} (PID {})",
                    child.id()
                );
                stop_server(child, group, admin_port).await;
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
                    Record::Running {
                        child,
                        group,
                        admin_port,
                        ..
                    } => Some(tokio::spawn(stop_server(child, group, admin_port))),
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

    /// Waits until both ports listen while the child lives, every listener
    /// held by a process of the server's group: the FrankenPHP that Octane
    /// starts, not a program that took a port, or another address of it,
    /// between its freeing and the spawn. A port shared with another program
    /// never becomes ready, and the start fails at its timeout. A listener
    /// whose holder the OS does not name counts, as in
    /// [`port_check::is_listening_as`].
    async fn wait_ready(
        child: &mut Child,
        group: &Group,
        launch: &OctaneLaunch,
    ) -> std::result::Result<(), String> {
        let start = std::time::Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(status)) => return Err(format!("it exited ({status})")),
                Ok(None) => {}
                Err(e) => return Err(format!("it could not be watched: {e}")),
            }
            let listening = |port: u16| {
                matches!(
                    super::port_holders(group, port),
                    super::PortHolders::Server | super::PortHolders::Unnamed
                )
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

    /// Stops a server: asks it to stop the way Octane does, then kills
    /// whatever remains of its group once the group has exited or the
    /// timeout passed. The `php` can exit before the FrankenPHP that drains
    /// its requests, so the group is waited for past it. A server that did
    /// not take the request is killed at once. Returns how the `php` ended.
    async fn stop_server(child: Child, group: Group, admin_port: u16) -> String {
        let asked = group.ask_to_stop(admin_port).await;
        tokio::task::spawn_blocking(move || wait_then_kill(child, &group, asked))
            .await
            .unwrap_or_else(|_| "stopped".into())
    }

    fn wait_then_kill(mut child: Child, group: &Group, asked: bool) -> String {
        let deadline =
            std::time::Instant::now() + if asked { STOP_TIMEOUT } else { Duration::ZERO };
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(100));
                }
                _ => break None,
            }
        };
        while status.is_some() && std::time::Instant::now() < deadline && group.runs() {
            std::thread::sleep(Duration::from_millis(100));
        }
        group.kill();
        let status = status.or_else(|| child.wait().ok());
        status.map_or_else(|| "stopped".into(), |status| status.to_string())
    }
}

/// The processes of a server on macOS and Linux: a process group its `php`
/// leads.
#[cfg(unix)]
mod group {
    use std::process::{Child, Command};

    /// A server's process group, whose id is the PID of its `php`.
    pub(super) struct Group(u32);

    impl Group {
        /// Spawns `command` as the leader of a process group of its own: a
        /// stop reaches the FrankenPHP that Octane starts as well as the
        /// `php` that started it.
        pub(super) fn spawn(command: &mut Command) -> std::io::Result<(Child, Group)> {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
            let child = command.spawn()?;
            let group = Group(child.id());
            Ok((child, group))
        }

        /// Whether the process `pid` belongs to the group.
        pub(super) fn contains(&self, pid: u32) -> bool {
            let Ok(pid) = libc::pid_t::try_from(pid) else {
                return false;
            };
            // SAFETY: getpgid only reads the group of a process; one that no
            // longer exists answers -1.
            let pgid = unsafe { libc::getpgid(pid) };
            u32::try_from(pgid).is_ok_and(|pgid| pgid == self.0)
        }

        /// Whether a process of the group still runs.
        pub(super) fn runs(&self) -> bool {
            group_runs(self.0)
        }

        /// Kills every process of the group.
        pub(super) fn kill(&self) {
            signal_group(self.0, libc::SIGKILL);
        }

        /// Sends SIGTERM to the group, which Octane answers by stopping
        /// FrankenPHP. The admin API is not needed for it.
        pub(super) async fn ask_to_stop(&self, _admin_port: u16) -> bool {
            signal_group(self.0, libc::SIGTERM);
            true
        }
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
}

/// The processes of a server on Windows: a job object. Octane starts
/// FrankenPHP through `cmd.exe`, which exits and leaves FrankenPHP without a
/// parent in the tree of the `php`, where a job holds every process its
/// members start.
#[cfg(windows)]
mod group {
    use std::io;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::os::windows::process::CommandExt;
    use std::process::{Child, Command};
    use std::time::Duration;

    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
    };
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicAccountingInformation,
        JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
        TerminateJobObject,
    };
    use windows_sys::Win32::System::Threading::{
        CREATE_NO_WINDOW, CREATE_SUSPENDED, OpenProcess, OpenThread,
        PROCESS_QUERY_LIMITED_INFORMATION, ResumeThread, THREAD_SUSPEND_RESUME,
    };

    /// How long the admin API of a server is given to take a stop.
    const STOP_REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

    /// A server's job object. Its `php` joins it before it runs, so every
    /// process it starts joins it too, and the job kills what it holds once
    /// its last handle closes: no server outlives the app, even one killed
    /// without its shutdown.
    pub(super) struct Group {
        job: OwnedHandle,
    }

    impl Group {
        /// Spawns `command` suspended, assigns it to a new job, then lets it
        /// run: nothing it starts can run outside the job.
        pub(super) fn spawn(command: &mut Command) -> io::Result<(Child, Group)> {
            let group = Group::new()?;
            command.creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED);
            let mut child = command.spawn()?;
            if let Err(e) = group.adopt(&child) {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e);
            }
            Ok((child, group))
        }

        fn new() -> io::Result<Group> {
            // SAFETY: no security attributes and no name, an anonymous job
            // whose only handle is the one returned.
            let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if raw.is_null() {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: a handle CreateJobObjectW just returned, owned here
            // alone.
            let job = unsafe { OwnedHandle::from_raw_handle(raw) };
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            // SAFETY: the structure is the one of the information class, with
            // its own size.
            let set = unsafe {
                SetInformationJobObject(
                    job.as_raw_handle(),
                    JobObjectExtendedLimitInformation,
                    std::ptr::from_ref(&limits).cast(),
                    size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                )
            };
            if set == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Group { job })
        }

        /// Assigns the suspended `child` to the job, then resumes it.
        fn adopt(&self, child: &Child) -> io::Result<()> {
            // SAFETY: both handles stay open for the call.
            let assigned = unsafe {
                AssignProcessToJobObject(self.job.as_raw_handle(), child.as_raw_handle())
            };
            if assigned == 0 {
                return Err(io::Error::last_os_error());
            }
            resume(child.id())
        }

        /// Whether the process `pid` belongs to the job.
        pub(super) fn contains(&self, pid: u32) -> bool {
            // SAFETY: OpenProcess only opens a handle, null when the process
            // is gone or out of reach.
            let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
            if raw.is_null() {
                return false;
            }
            // SAFETY: a handle OpenProcess just returned, owned here alone.
            let process = unsafe { OwnedHandle::from_raw_handle(raw) };
            let mut inside = 0;
            // SAFETY: both handles stay open for the call, and `inside` is
            // written only.
            let asked = unsafe {
                IsProcessInJob(
                    process.as_raw_handle(),
                    self.job.as_raw_handle(),
                    &mut inside,
                )
            };
            asked != 0 && inside != 0
        }

        /// Whether a process of the job still runs. A job that cannot be
        /// read counts as running, which leaves its kill to the timeout.
        pub(super) fn runs(&self) -> bool {
            let mut accounting = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
            // SAFETY: the structure is the one of the information class, with
            // its own size, and no length is asked back.
            let read = unsafe {
                QueryInformationJobObject(
                    self.job.as_raw_handle(),
                    JobObjectBasicAccountingInformation,
                    std::ptr::from_mut(&mut accounting).cast(),
                    size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
                    std::ptr::null_mut(),
                )
            };
            read == 0 || accounting.ActiveProcesses > 0
        }

        /// Kills every process of the job.
        pub(super) fn kill(&self) {
            // SAFETY: the job handle stays open for the call.
            unsafe {
                TerminateJobObject(self.job.as_raw_handle(), 1);
            }
        }

        /// Asks the server's FrankenPHP to stop through its admin API, as
        /// `octane:stop` does where no signal reaches it: Octane's `php`
        /// exits once its server has. `octane:start` takes no admin host
        /// and binds the API on `localhost`, so the request goes to that
        /// name, whichever loopback it resolves to, as Octane's own stop
        /// does. It goes only to a port every listener of which belongs to
        /// the job: a server that exited may have left its admin port to
        /// another program, another Caddy's admin API for one, and a
        /// program listening on the other loopback of the same port could
        /// take a request to `localhost`. False when the API did not take
        /// the request, or a process outside the job listens on its port,
        /// or none does.
        pub(super) async fn ask_to_stop(&self, admin_port: u16) -> bool {
            if super::port_holders(self, admin_port) != super::PortHolders::Server {
                return false;
            }
            let Ok(client) = crate::infra::http::reqwest::Client::builder()
                .no_proxy()
                .timeout(STOP_REQUEST_TIMEOUT)
                .build()
            else {
                return false;
            };
            client
                .post(format!("http://localhost:{admin_port}/stop"))
                .send()
                .await
                .is_ok_and(|response| response.status().is_success())
        }
    }

    /// Resumes the only thread of the process `pid`, created suspended. The
    /// standard library keeps no handle to that thread, so it is found in a
    /// snapshot of the threads of the system.
    fn resume(pid: u32) -> io::Result<()> {
        // SAFETY: a snapshot of every thread, the process id unused for it.
        let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
        if raw == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a handle CreateToolhelp32Snapshot just returned, owned here
        // alone.
        let snapshot = unsafe { OwnedHandle::from_raw_handle(raw) };
        let mut entry = THREADENTRY32 {
            dwSize: size_of::<THREADENTRY32>() as u32,
            ..THREADENTRY32::default()
        };
        // SAFETY: the snapshot stays open, and the entry carries its size.
        let mut listed = unsafe { Thread32First(snapshot.as_raw_handle(), &mut entry) } != 0;
        while listed {
            if entry.th32OwnerProcessID == pid {
                // SAFETY: OpenThread only opens a handle, null on failure.
                let raw = unsafe { OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID) };
                if raw.is_null() {
                    return Err(io::Error::last_os_error());
                }
                // SAFETY: a handle OpenThread just returned, owned here alone.
                let thread = unsafe { OwnedHandle::from_raw_handle(raw) };
                // SAFETY: the thread handle stays open for the call.
                if unsafe { ResumeThread(thread.as_raw_handle()) } == u32::MAX {
                    return Err(io::Error::last_os_error());
                }
                return Ok(());
            }
            // SAFETY: as for the first entry.
            listed = unsafe { Thread32Next(snapshot.as_raw_handle(), &mut entry) } != 0;
        }
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("no thread of process {pid} to resume"),
        ))
    }
}

/// Who holds the listeners of a port, as the OS reports them.
#[derive(Debug, PartialEq, Eq)]
enum PortHolders {
    /// Nothing listens on the port, or its sockets could not be read.
    Free,
    /// Something listens, and the OS names the holder of no listener.
    Unnamed,
    /// Every listener has its holders named, all in the server's group.
    Server,
    /// The OS names the holders of some listeners only, all in the server's
    /// group: whether the others are the server's is not known yet.
    Unresolved,
    /// Another program holds one of its listeners.
    Shared,
}

/// The holders of the listeners of `port`. A port has a listener for each
/// address it is bound on, the IPv4 and the IPv6 loopback among them, and
/// Octane reaches the admin API by `localhost`, which may resolve to
/// either: a port is the server's only when every one of its listeners is
/// (#515).
fn port_holders(group: &group::Group, port: u16) -> PortHolders {
    holders_of(
        crate::domain::services::core::port_check::listening_socket_holders(port)
            .ok()
            .flatten(),
        |pid| group.contains(pid),
    )
}

/// [`port_holders`] on the holders the OS gave for each listener, `None`
/// when nothing listens.
fn holders_of(sockets: Option<Vec<Vec<u32>>>, in_group: impl Fn(u32) -> bool) -> PortHolders {
    let Some(sockets) = sockets.filter(|sockets| !sockets.is_empty()) else {
        return PortHolders::Free;
    };
    if sockets.iter().flatten().any(|&pid| !in_group(pid)) {
        PortHolders::Shared
    } else if sockets.iter().all(Vec::is_empty) {
        PortHolders::Unnamed
    } else if sockets.iter().any(Vec::is_empty) {
        PortHolders::Unresolved
    } else {
        PortHolders::Server
    }
}

#[cfg(test)]
#[path = "native_octane_tests.rs"]
mod tests;
