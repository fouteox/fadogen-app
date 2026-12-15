//! Process ownership, listener identity and output capture shared by Octane and project processes.
use group::Group;
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;

pub(crate) struct Captured {
    pub child: Child,
    pub group: Group,
    pub output: Output,
    pub readers: Vec<std::thread::JoinHandle<()>>,
}

impl Captured {
    pub fn spawn(command: &mut Command, prefix: String) -> std::io::Result<Self> {
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let (mut child, group) = Group::spawn(command)?;
        log::info!("{prefix} Started with PID {}", child.id());
        let output: Output = Arc::default();
        let mut readers = Vec::new();
        if let Some(stdout) = child.stdout.take() {
            readers.push(collect_output(stdout, prefix.clone(), output.clone()));
        }
        if let Some(stderr) = child.stderr.take() {
            readers.push(collect_output(stderr, prefix, output.clone()));
        }
        Ok(Self {
            child,
            group,
            output,
            readers,
        })
    }
}

/// How many lines of its output a server keeps for its project page.
const OUTPUT_LINES: usize = 40;

pub(crate) type Output = Arc<parking_lot::Mutex<VecDeque<String>>>;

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

/// The processes of a server on macOS and Linux: a process group its `php`
/// leads.
#[cfg(unix)]
pub(crate) mod group {
    use crate::infra::pid::positive_pid;
    use nix::sys::signal::{Signal, killpg};
    use nix::unistd::getpgid;
    use std::process::{Child, Command};

    /// A server's process group, whose id is the PID of its `php`.
    pub(crate) struct Group(u32);

    impl Group {
        /// Spawns `command` as the leader of a process group of its own: a
        /// stop reaches the FrankenPHP that Octane starts as well as the
        /// `php` that started it.
        pub(crate) fn spawn(command: &mut Command) -> std::io::Result<(Child, Group)> {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
            let child = command.spawn()?;
            let group = Group(child.id());
            Ok((child, group))
        }

        /// Whether the process `pid` belongs to the group.
        pub(crate) fn contains(&self, pid: u32) -> bool {
            positive_pid(pid)
                .and_then(|pid| getpgid(Some(pid)).ok())
                .is_some_and(|group| Some(group) == positive_pid(self.0))
        }

        /// Whether a process of the group still runs.
        pub(crate) fn runs(&self) -> bool {
            group_runs(self.0)
        }

        /// Kills every process of the group.
        pub(crate) fn kill(&self) {
            signal_group(self.0, Signal::SIGKILL);
        }

        /// Sends SIGTERM to the group, which Octane answers by stopping
        /// FrankenPHP. The admin API is not needed for it.
        pub(crate) async fn ask_to_stop(&self, _admin_port: u16) -> bool {
            signal_group(self.0, Signal::SIGTERM);
            true
        }
    }

    /// Sends `signal` to the process group `pgid`, the group a server's
    /// `php` leads.
    fn signal_group(pgid: u32, signal: Signal) {
        if let Some(group) = positive_pid(pgid) {
            let _ = killpg(group, signal);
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
    pub(crate) fn runs_in_group(stat: &str, pgid: u32) -> bool {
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
        positive_pid(pgid).is_some_and(|group| killpg(group, None).is_ok())
    }
}

/// The processes of a server on Windows: a job object. Octane starts
/// FrankenPHP through `cmd.exe`, which exits and leaves FrankenPHP without a
/// parent in the tree of the `php`, where a job holds every process its
/// members start.
#[cfg(windows)]
pub(crate) mod group {
    use std::io;
    use std::os::windows::io::{AsHandle, AsRawHandle};
    use std::os::windows::process::CommandExt;
    use std::process::{Child, Command};
    use std::time::Duration;

    use parking_lot::Mutex;
    use process_wrap::std::resume_process;
    use win32job::{ExtendedLimitInfo, Job};
    use windows_sys::Win32::System::Threading::{CREATE_NO_WINDOW, CREATE_SUSPENDED};

    /// How long the admin API of a server is given to take a stop.
    const STOP_REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

    /// A server's job object. Its `php` joins it before it runs, so every
    /// process it starts joins it too, and the job kills what it holds once
    /// its last handle closes: no server outlives the app, even one killed
    /// without its shutdown.
    pub(crate) struct Group {
        job: Mutex<Option<Job>>,
    }

    impl Group {
        /// Assign the suspended process before any of its children can start.
        pub(crate) fn spawn(command: &mut Command) -> io::Result<(Child, Group)> {
            let mut limits = ExtendedLimitInfo::new();
            limits.limit_kill_on_job_close();
            let job = Job::create_with_limit_info(&limits)?;
            command.creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED);
            let mut child = command.spawn()?;
            if let Err(error) = Self::adopt(&job, &child) {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
            Ok((
                child,
                Group {
                    job: Mutex::new(Some(job)),
                },
            ))
        }

        fn adopt(job: &Job, child: &Child) -> io::Result<()> {
            job.assign_process(child.as_raw_handle() as isize)?;
            resume_process(child.as_handle())
        }

        /// Only a confirmed member may receive an admin request.
        pub(crate) fn contains(&self, pid: u32) -> bool {
            self.job.lock().as_ref().is_some_and(|job| {
                job.query_process_id_list()
                    .is_ok_and(|members| members.contains(&(pid as usize)))
            })
        }

        /// If accounting fails, wait for the timeout before closing the job.
        pub(crate) fn runs(&self) -> bool {
            self.job.lock().as_ref().is_some_and(|job| {
                !job.query_basic_and_io_accounting_info()
                    .is_ok_and(|info| info.active_processes == 0)
            })
        }

        /// Closing the sole handle terminates all members, including descendants.
        pub(crate) fn kill(&self) {
            drop(self.job.lock().take());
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
        pub(crate) async fn ask_to_stop(&self, admin_port: u16) -> bool {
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
}

/// Who holds the listeners of a port, as the OS reports them.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum PortHolders {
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
pub(crate) fn port_holders(group: &group::Group, port: u16) -> PortHolders {
    holders_of(
        crate::domain::services::core::port_check::listening_socket_holders(port)
            .ok()
            .flatten(),
        |pid| group.contains(pid),
    )
}

/// [`port_holders`] on the holders the OS gave for each listener, `None`
/// when nothing listens.
pub(crate) fn holders_of(
    sockets: Option<Vec<Vec<u32>>>,
    in_group: impl Fn(u32) -> bool,
) -> PortHolders {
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
