mod build;
pub mod development;
#[cfg(unix)]
mod orphans;
use super::error::{ProjectError, Result as ProjectResult};
pub(crate) mod waiting;
use super::server;
pub mod plan;
pub mod sharing;
pub mod vite;

use crate::domain::services::core::port_check::listening_socket_holders;
use crate::domain::services::core::supervised::{Captured, Output, PortHolders, holders_of};
use parking_lot::Mutex;
use std::collections::BTreeMap;
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

const BUILD_TIMEOUT: Duration = Duration::from_secs(20 * 60);

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, specta::Type)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum Status {
    Starting,
    Stopped,
    Paused,
    Running,
    Exited { reason: String },
}

#[derive(serde::Serialize, specta::Type)]
pub struct ProcessView {
    pub name: String,
    pub status: Status,
    pub output: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<build::ProjectBuild>,
}

#[derive(serde::Serialize, specta::Type)]
pub struct ProjectActivity {
    compiled: Option<Status>,
    ports: BTreeMap<u16, Status>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    active: Vec<String>,
}

struct Record {
    #[cfg(unix)]
    instance: uuid::Uuid,
    command: Command,
    running: Option<Captured>,
    status: Status,
    output: Output,
    build: Option<build::Monitor>,
    port: Option<u16>,
    pages: Option<waiting::Pages>,
    started: Instant,
    generation: Arc<()>,
    watcher: Option<(notify::RecommendedWatcher, tokio::task::JoinHandle<()>)>,
}

impl Record {
    fn restart(&mut self, id: &str, name: &str) -> std::io::Result<()> {
        self.stop();
        self.build = None;
        let (process, build) = build::spawn(&mut self.command, id, name).inspect_err(|error| {
            self.status = Status::Exited {
                reason: error.to_string(),
            };
        })?;
        self.build = build;
        self.output = process.output.clone();
        self.running = Some(process);
        self.status = Status::Starting;
        self.started = Instant::now();
        Ok(())
    }

    fn publish(&self, status: Option<&Status>) {
        let Some(pages) = &self.pages else { return };
        let lines = if matches!(status, Some(Status::Starting | Status::Exited { .. })) {
            let output = self.output.lock();
            output
                .iter()
                .skip(output.len().saturating_sub(30))
                .cloned()
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        if let Err(error) = pages.publish(status, &lines) {
            log::error!("Failed to publish process status: {error}");
        }
    }

    fn stop(&mut self) {
        self.publish(None);
        // Ownership of a port can only be read while its holder lives.
        let address = self
            .command
            .get_current_dir()
            .and_then(|root| sharing::Address::ending_with(root, |pid| self.owns(pid)));
        if let Some(mut process) = self.running.take() {
            process.group.kill();
            #[cfg(unix)]
            if let Err(error) = orphans::sweep(orphans::INSTANCE, self.instance) {
                log::warn!("Could not stop nested process groups: {error}");
            }
            let _ = process.child.wait();
            if let Some(address) = address {
                address.withdraw();
            }
        }
    }

    /// Whether `pid` belongs to the running process. Air puts the application
    /// in its own Unix process group, so the per-launch identity counts too.
    fn owns(&self, pid: u32) -> bool {
        let owned = self
            .running
            .as_ref()
            .is_some_and(|process| process.group.contains(pid));
        #[cfg(unix)]
        let owned = owned || orphans::member(pid, self.instance);
        owned
    }

    fn poll(&mut self) {
        let Some(process) = &mut self.running else {
            return;
        };
        let reason = match process.child.try_wait() {
            Ok(Some(exit)) => exit.to_string(),
            Err(error) => error.to_string(),
            Ok(None) => {
                if let Some(port) = self.port {
                    let sockets = listening_socket_holders(port).ok().flatten();
                    match holders_of(sockets, |pid| self.owns(pid)) {
                        PortHolders::Server => {
                            if self.status != Status::Running
                                && let Some(build) = &self.build
                            {
                                build.lock().ready();
                            }
                            self.started = Instant::now();
                            self.status = Status::Running;
                            return;
                        }
                        PortHolders::Shared => format!("Port {port} belongs to another process"),
                        _ if self.started.elapsed() >= BUILD_TIMEOUT => {
                            format!("Timed out waiting for port {port}")
                        }
                        _ => {
                            self.status = Status::Starting;
                            return;
                        }
                    }
                } else {
                    self.status = Status::Running;
                    return;
                }
            }
        };
        self.stop();
        self.status = Status::Exited { reason };
    }

    fn shutdown(&mut self) {
        if let Some((_, task)) = self.watcher.take() {
            task.abort();
        }
        self.stop();
    }
}

impl Drop for Record {
    fn drop(&mut self) {
        self.shutdown();
    }
}

type Records = BTreeMap<String, BTreeMap<String, Record>>;

#[derive(Clone, Default)]
pub struct Supervisor {
    #[cfg(unix)]
    session: Arc<tokio::sync::OnceCell<uuid::Uuid>>,
    shutdown: tokio_util::sync::CancellationToken,
    records: Arc<Mutex<Records>>,
    pub gestures: Arc<tokio::sync::Mutex<()>>,
}

struct SetupProcess(Captured);

impl Drop for SetupProcess {
    fn drop(&mut self) {
        self.0.group.kill();
        let _ = self.0.child.wait();
    }
}

impl Supervisor {
    pub async fn setup<T>(&self, task: impl Future<Output = ProjectResult<T>>) -> ProjectResult<T> {
        self.shutdown
            .run_until_cancelled(task)
            .await
            .ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::Interrupted,
                    "Project setup cancelled on shutdown",
                )
            })?
    }

    pub async fn run_setup(&self, mut cmd: Command, label: &str) -> ProjectResult<()> {
        self.identify(&mut cmd).await?;
        let mut install = SetupProcess(Captured::spawn(&mut cmd, format!("[{label}]"))?);
        loop {
            if let Some(status) = install.0.child.try_wait()? {
                if status.success() {
                    return Ok(());
                }
                return Err(ProjectError::CommandFailed {
                    command: label.into(),
                    exit_code: status.code().unwrap_or(-1),
                    stderr: install
                        .0
                        .output
                        .lock()
                        .iter()
                        .cloned()
                        .collect::<Vec<_>>()
                        .join("\n"),
                });
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    #[cfg(unix)]
    pub async fn session(&self) -> crate::infra::error::Result<uuid::Uuid> {
        self.session
            .get_or_try_init(|| async {
                tokio::task::spawn_blocking(orphans::begin)
                    .await
                    .map_err(|error| std::io::Error::other(error.to_string()))?
            })
            .await
            .copied()
    }

    pub async fn identify(&self, _command: &mut Command) -> crate::infra::error::Result<()> {
        #[cfg(unix)]
        _command.env(orphans::OWNER, self.session().await?.to_string());
        Ok(())
    }

    pub fn is_running(&self, id: &str, name: &str) -> bool {
        self.records
            .lock()
            .get(id)
            .and_then(|project| project.get(name))
            .is_some_and(|record| record.running.is_some())
    }
    /// One snapshot for the project list, without copying private logs across IPC.
    pub fn activity(&self) -> BTreeMap<String, ProjectActivity> {
        self.records
            .lock()
            .iter()
            .filter_map(|(id, records)| {
                let compiled = records
                    .get("dev:server")
                    .map(|record| record.status.clone());
                let ports: BTreeMap<_, _> = records
                    .iter()
                    .filter(|(name, _)| !name.starts_with("dev:"))
                    .filter_map(|(_, record)| Some((record.port?, record.status.clone())))
                    .collect();
                let active: Vec<_> = records
                    .iter()
                    .filter(|(_, r)| {
                        matches!(
                            r.status,
                            Status::Running | Status::Starting | Status::Paused
                        )
                    })
                    .map(|(name, _)| name.clone())
                    .collect();
                if compiled.is_none() && ports.is_empty() && active.is_empty() {
                    return None;
                }
                Some((
                    id.clone(),
                    ProjectActivity {
                        compiled,
                        ports,
                        active,
                    },
                ))
            })
            .collect()
    }

    /// Observe the compiled server independently of siblings with their own ports.
    pub(crate) fn compiled_server_states(&self) -> BTreeMap<String, Status> {
        self.records
            .lock()
            .iter()
            .filter_map(|(id, records)| {
                let server = records.get("dev:server")?;
                Some((id.clone(), server.status.clone()))
            })
            .collect()
    }

    pub fn views(&self, id: &str) -> Vec<ProcessView> {
        self.records
            .lock()
            .get(id)
            .into_iter()
            .flatten()
            .map(|(name, record)| ProcessView {
                name: name.clone(),
                status: record.status.clone(),
                output: record.output.lock().iter().cloned().collect(),
                build: record.build.as_ref().map(|tracker| {
                    tracker
                        .lock()
                        .view(&record.status, record.watcher.is_some())
                }),
            })
            .collect()
    }

    pub fn start(
        &self,
        id: &str,
        name: &str,
        mut cmd: Command,
        port: Option<u16>,
    ) -> std::io::Result<()> {
        let mut records = self.records.lock();
        if self.shutdown.is_cancelled() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "Application shutting down",
            ));
        }
        let project = records.entry(id.into()).or_default();
        if project
            .get(name)
            .is_some_and(|r| r.running.is_some() || r.status == Status::Paused)
        {
            return Ok(());
        }
        #[cfg(unix)]
        let instance = uuid::Uuid::new_v4();
        #[cfg(unix)]
        cmd.env(orphans::INSTANCE, instance.to_string());
        let pages = port
            .map(|port| waiting::Pages::project(id, Some(port)))
            .transpose()
            .map_err(std::io::Error::other)?;
        if let Some(pages) = &pages {
            pages.publish(Some(&Status::Starting), &[])?;
        }
        let (process, build) = build::spawn(&mut cmd, id, name).inspect_err(|error| {
            if let Some(pages) = &pages {
                let _ = pages.publish(
                    Some(&Status::Exited {
                        reason: error.to_string(),
                    }),
                    &[],
                );
            }
        })?;
        let generation = Arc::new(());
        project.insert(
            name.into(),
            Record {
                #[cfg(unix)]
                instance,
                command: cmd,
                status: Status::Starting,
                output: process.output.clone(),
                build,
                port,
                pages,
                running: Some(process),
                started: Instant::now(),
                generation: generation.clone(),
                watcher: None,
            },
        );
        let (id, name) = (id.to_owned(), name.to_owned());
        let weak = Arc::downgrade(&self.records);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_millis(500)).await;
                let Some(records) = weak.upgrade() else { break };
                let (id, name, generation) = (id.clone(), name.clone(), generation.clone());
                let poll = tokio::task::spawn_blocking(move || {
                    let mut records = records.lock();
                    let Some(record) = records
                        .get_mut(&id)
                        .and_then(|project| project.get_mut(&name))
                    else {
                        return false;
                    };
                    if !Arc::ptr_eq(&record.generation, &generation) {
                        return false;
                    }
                    record.poll();
                    record.publish(Some(&record.status));
                    record.running.is_some()
                        || record.watcher.is_some()
                        || record.status == Status::Paused
                });
                if !matches!(poll.await, Ok(true)) {
                    break;
                }
            }
        });
        Ok(())
    }

    pub fn watch(
        &self,
        id: &str,
        name: &str,
        root: &std::path::Path,
        filter: plan::Command,
    ) -> crate::domain::services::error::Result<()> {
        use crate::domain::services::{error::ServiceError, mode::octane::watch_project};
        let mut records = self.records.lock();
        let Some(record) = records
            .get_mut(id)
            .and_then(|project| project.get_mut(name))
        else {
            return Ok(());
        };
        let weak = Arc::downgrade(&self.records);
        let generation = record.generation.clone();
        let (id, name) = (id.to_owned(), name.to_owned());
        let slug = id.clone();
        let reload: crate::domain::services::mode::octane::OctaneReload = Arc::new(move || {
            let restart = || {
                let Some(records) = weak.upgrade() else {
                    return Ok(());
                };
                let mut records = records.lock();
                let Some(record) = records
                    .get_mut(&id)
                    .and_then(|project| project.get_mut(&name))
                else {
                    return Ok(());
                };
                if !Arc::ptr_eq(&record.generation, &generation) {
                    return Ok(());
                }
                record
                    .restart(&id, &name)
                    .map_err(|error| ServiceError::InitFailed(error.to_string()))
            };
            Box::pin(std::future::ready(restart()))
        });
        let base = root.to_path_buf();
        record.watcher = Some(watch_project(
            reload,
            slug,
            root,
            Duration::from_millis(300),
            move |event| {
                event.paths.iter().any(|path| {
                    path.strip_prefix(&base)
                        .is_ok_and(|relative| filter.watches(relative))
                })
            },
        )?);
        Ok(())
    }

    pub fn retain_projects(&self, living: &std::collections::HashSet<String>) {
        self.records.lock().retain(|id, _| living.contains(id));
    }

    pub fn forget(&self, id: &str, name: &str) {
        let removed = self
            .records
            .lock()
            .get_mut(id)
            .and_then(|project| project.remove(name));
        drop(removed);
    }

    pub fn stop(&self, id: &str, name: Option<&str>) {
        let mut records = self.records.lock();
        if let Some(name) = name {
            if let Some(record) = records
                .get_mut(id)
                .and_then(|project| project.get_mut(name))
            {
                record.shutdown();
                record.status = Status::Stopped;
                record.generation = Arc::new(());
            }
        } else {
            records.remove(id);
        }
    }

    pub async fn stop_all(&self) {
        self.shutdown.cancel();
        let _guard = self.gestures.lock().await;
        self.records.lock().clear();
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn shutdown_interrupts_install_and_rejects_queued_starts() {
        let supervisor = Supervisor::default();
        supervisor.session.set(uuid::Uuid::new_v4()).unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let marker = tmp.path().join("pid");
        let setup = supervisor.clone();
        let mut cmd = Command::new("/bin/sh");
        cmd.current_dir(tmp.path())
            .args(["-c", "echo $$ > pid; exec sleep 60"]);
        let task = tokio::spawn(async move {
            let _guard = setup.gestures.lock().await;
            setup.setup(setup.run_setup(cmd, "npm install")).await
        });
        let pid: u32 = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Some(pid) = std::fs::read_to_string(&marker)
                    .ok()
                    .and_then(|s| s.trim().parse().ok())
                {
                    break pid;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        tokio::time::timeout(Duration::from_secs(3), supervisor.stop_all())
            .await
            .unwrap();
        assert!(task.await.unwrap().is_err());
        assert!(nix::unistd::getpgid(crate::infra::pid::positive_pid(pid)).is_err());
        assert!(supervisor.setup(async { Ok(()) }).await.is_err());
    }

    #[tokio::test]
    async fn a_running_sibling_does_not_hide_a_compiled_server_exit() {
        let supervisor = Supervisor::default();
        for (name, script) in [("manual", "exec sleep 60"), ("dev:server", "exit 7")] {
            let mut command = Command::new("/bin/sh");
            command.args(["-c", script]);
            supervisor.start("shop", name, command, None).unwrap();
        }
        tokio::time::timeout(Duration::from_secs(5), async {
            while !matches!(
                supervisor.compiled_server_states()["shop"],
                Status::Exited { .. }
            ) {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .unwrap();
        assert!(matches!(
            supervisor.activity()["shop"].compiled,
            Some(Status::Exited { .. })
        ));
        supervisor.stop_all().await;
        assert!(supervisor.compiled_server_states().is_empty());
    }

    #[tokio::test]
    async fn an_exit_keeps_its_own_output_without_restarting_or_stopping_siblings() {
        let supervisor = Supervisor::default();
        for (name, script) in [
            ("queue", "echo queue; exit 7"),
            ("server", "echo listening; sleep 60"),
        ] {
            let mut command = Command::new("/bin/sh");
            command.args(["-c", script]);
            supervisor.start("shop", name, command, None).unwrap();
        }
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let views = supervisor.views("shop");
                if matches!(views[0].status, Status::Exited { .. })
                    && views[1].status == Status::Running
                    && !views[0].output.is_empty()
                    && !views[1].output.is_empty()
                {
                    assert_eq!(views[0].output, ["queue"]);
                    assert_eq!(views[1].output, ["listening"]);
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(supervisor.activity()["shop"].active, ["server"]);
        supervisor.stop("shop", Some("server"));
        let stopped = supervisor.views("shop");
        assert_eq!(stopped[0].name, "queue");
        assert_eq!(stopped[1].status, Status::Stopped);
        // The list needs the status of each manual port, even when its process exits.
        {
            let mut records = supervisor.records.lock();
            let project = records.get_mut("shop").unwrap();
            project.get_mut("queue").unwrap().port = Some(8000);
            project.get_mut("server").unwrap().port = Some(3000);
        }
        let activity = supervisor.activity();
        assert!(activity["shop"].compiled.is_none());
        assert_eq!(activity["shop"].ports[&3000], Status::Stopped);
        assert!(matches!(
            activity["shop"].ports[&8000],
            Status::Exited { .. }
        ));
        let mut restart = Command::new("/bin/sh");
        restart.args(["-c", "sleep 30"]);
        supervisor.start("shop", "server", restart, None).unwrap();
        assert!(supervisor.is_running("shop", "server"));
        supervisor.stop_all().await;
        assert!(supervisor.views("shop").is_empty());
    }
}
