#[cfg(unix)]
mod orphans;
pub(crate) mod waiting;
use super::server;
pub mod plan;
pub mod sharing;

use crate::domain::services::core::supervised::{Captured, Output, PortHolders, port_holders};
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
}

struct Record {
    command: Command,
    running: Option<Captured>,
    status: Status,
    output: Output,
    port: Option<u16>,
    pages: Option<waiting::Pages>,
    started: Instant,
    generation: Arc<()>,
    watcher: Option<(notify::RecommendedWatcher, tokio::task::JoinHandle<()>)>,
}

impl Record {
    fn restart(&mut self, id: &str, name: &str) -> std::io::Result<()> {
        self.stop();
        let process =
            Captured::spawn(&mut self.command, format!("[{id}/{name}]")).inspect_err(|error| {
                self.status = Status::Exited {
                    reason: error.to_string(),
                };
            })?;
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
        if let Some(mut process) = self.running.take() {
            process.group.kill();
            let _ = process.child.wait();
        }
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
                    match port_holders(&process.group, port) {
                        PortHolders::Server => {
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
    records: Arc<Mutex<Records>>,
    pub gestures: Arc<tokio::sync::Mutex<()>>,
}

impl Supervisor {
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
    pub fn activity(&self) -> BTreeMap<String, Status> {
        self.records
            .lock()
            .iter()
            .filter_map(|(id, records)| {
                let active = records
                    .values()
                    .filter(|record| record.running.is_some())
                    .max_by_key(|record| {
                        (record.port.is_some(), record.status == Status::Running)
                    })?;
                Some((id.clone(), active.status.clone()))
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
        let project = records.entry(id.into()).or_default();
        if project
            .get(name)
            .is_some_and(|r| r.running.is_some() || r.status == Status::Paused)
        {
            return Ok(());
        }
        let pages = port
            .map(|port| waiting::Pages::project(id, Some(port)))
            .transpose()
            .map_err(std::io::Error::other)?;
        if let Some(pages) = &pages {
            pages.publish(Some(&Status::Starting), &[])?;
        }
        let process = Captured::spawn(&mut cmd, format!("[{id}/{name}]")).inspect_err(|error| {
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
                command: cmd,
                status: Status::Starting,
                output: process.output.clone(),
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
        let _guard = self.gestures.lock().await;
        self.records.lock().clear();
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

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
        assert_eq!(supervisor.activity()["shop"], Status::Running);
        supervisor.stop("shop", Some("server"));
        let stopped = supervisor.views("shop");
        assert_eq!(stopped[0].name, "queue");
        assert_eq!(stopped[1].status, Status::Stopped);
        assert!(supervisor.activity().is_empty());
        let mut restart = Command::new("/bin/sh");
        restart.args(["-c", "sleep 30"]);
        supervisor
            .start("shop", "server", restart, None)
            .unwrap();
        assert!(supervisor.is_running("shop", "server"));
        supervisor.stop_all().await;
        assert!(supervisor.views("shop").is_empty());
    }
}
