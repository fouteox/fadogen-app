//! Directory watching: the projects of a watched directory are discovered,
//! removed and read again as their files change, for as long as the app runs.

mod signs;

use super::discovery::{deleted_from_its_parent, deleted_while_away, discovered};
use super::error::ProjectError;
use super::model::{Project, WatchedDirectory};
use super::server::{ProjectServer, detect};
use super::service::{ProjectService, on_project_registered, on_projects_registered_batch};
use crate::domain::services::caddy::RunningCaddy;
use crate::domain::services::php::RunningFpm;

type Result<T> = super::error::Result<T>;
use crate::shared::constants::events;
use crate::shared::event_emitter::EventEmitter;
use crate::shared::events as typed_events;

use log::{debug, error, info, warn};
use notify::event::{ModifyKind, RemoveKind};
use notify::{Config, Event, EventKindMask, RecommendedWatcher, RecursiveMode, Watcher};
use parking_lot::Mutex;
use signs::Change;
use sqlx::SqlitePool;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::Duration;
use tokio::sync::RwLock;
use tokio::time::{Instant, sleep_until};

/// How long the files of a project are left to settle before it is read again:
/// a checkout or an editor touches several of them at once.
const SETTLE: Duration = Duration::from_secs(1);

/// Whether one recursive watch covers the projects of a directory. macOS
/// delivers the whole tree whatever the mode, and limits the paths a process
/// watches; Windows holds one handle per watched path. Under Linux a recursive
/// watch is one inotify watch per folder, `node_modules` included, so only
/// the folders [`signs::folders`] names are watched.
const RECURSIVE: bool = !cfg!(target_os = "linux");

/// Holds a directory watcher. The watcher stops when this is dropped.
pub struct WatcherHandle {
    _watcher: Arc<Mutex<RecommendedWatcher>>,
}

/// Cleanup the deletion paths run once a project row vanished, wired by the
/// application layer: in Container mode the deleted project's deposited
/// Units are removed, serialized with the mode switches (review of PR #63).
/// The watcher knows nothing about Podman or the mode lock; the closure
/// carries what it needs and surfaces its own failures.
pub type DeletedProjectCleanup =
    Arc<dyn Fn() -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> + Send + Sync>;

/// What follows a project whose server changed, wired by the application
/// layer: its processes stop and the Proxy local and a running tunnel render
/// it again. Runs under `mode_lock`.
pub type ServerChanged = Arc<
    dyn Fn(String) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> + Send + Sync,
>;

/// Everything a directory watcher needs to register, reconfigure and clean
/// up projects: grouped so the wiring travels as one value instead of a
/// parameter list Clippy would rightly refuse.
#[derive(Clone)]
pub struct WatcherWiring {
    pub emitter: EventEmitter,
    pub service: ProjectService,
    pub pool: SqlitePool,
    pub running_fpm: Arc<RwLock<HashMap<String, RunningFpm>>>,
    pub caddy_running: Arc<RwLock<Option<RunningCaddy>>>,
    pub deleted_cleanup: DeletedProjectCleanup,
    pub mode_lock: Arc<tokio::sync::Mutex<()>>,
    pub server_changed: ServerChanged,
    /// The per-project reconciliation failures: a deletion the watcher
    /// cannot perform (a refused tombstone) has no caller and no replayed
    /// event. Recorded under the PROJECT, the global sweep slot is
    /// cleared by retries that cannot delete the row, while this entry
    /// survives until the row is actually gone (pruned by the deletion
    /// sweep) and the startup catch-up replays the deletion (review of
    /// PR #63).
    pub project_errors: Arc<RwLock<HashMap<String, super::model::ProjectReconciliationError>>>,
}

/// Follows a directory and its projects: what changed while nothing watched
/// is caught up first.
pub fn start_directory_watcher(
    wiring: WatcherWiring,
    path: PathBuf,
    watched_dir_id: String,
) -> Result<WatcherHandle> {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();

    let kinds = EventKindMask::CREATE
        | EventKindMask::REMOVE
        | EventKindMask::MODIFY_NAME
        | EventKindMask::MODIFY_DATA;
    let directory = path.clone();
    let mut watcher = RecommendedWatcher::new(
        move |event: notify::Result<Event>| match event {
            Ok(event) => {
                if let Some(change) = signs::read(&directory, event) {
                    let _ = tx.send(change);
                }
            }
            Err(e) => warn!("[Watcher] Filesystem event error: {e}"),
        },
        Config::default().with_event_kinds(kinds),
    )
    .map_err(|e| ProjectError::WatcherError(e.to_string()))?;

    let mode = if RECURSIVE {
        RecursiveMode::Recursive
    } else {
        RecursiveMode::NonRecursive
    };
    watcher
        .watch(&path, mode)
        .map_err(|e| ProjectError::WatcherError(e.to_string()))?;

    let watcher = Arc::new(Mutex::new(watcher));
    let directory = Directory {
        wiring,
        path,
        id: watched_dir_id,
        watcher: Arc::downgrade(&watcher),
    };
    tokio::spawn(directory.follow(rx));

    Ok(WatcherHandle { _watcher: watcher })
}

/// A watched directory, as the task that follows it holds it. The watcher is
/// the handle's to drop, which closes the channel and ends the task.
struct Directory {
    wiring: WatcherWiring,
    path: PathBuf,
    id: String,
    watcher: Weak<Mutex<RecommendedWatcher>>,
}

impl Directory {
    async fn follow(self, mut changes: tokio::sync::mpsc::UnboundedReceiver<Change>) {
        self.catch_up().await;
        let mut touched = BTreeSet::new();
        let mut lost = false;
        let mut settled = None;
        loop {
            let settles = async {
                match settled {
                    Some(at) => sleep_until(at).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                change = changes.recv() => {
                    match change {
                        None => return,
                        Some(Change::Entry(event)) => {
                            touched.extend(event.paths.iter().cloned());
                            handle_fs_event(&self.wiring, &self.id, event).await;
                        }
                        Some(Change::Files(projects)) => touched.extend(projects),
                        Some(Change::Lost) => lost = true,
                    }
                    settled.get_or_insert_with(|| Instant::now() + SETTLE);
                }
                () = settles => {
                    settled = None;
                    let touched = std::mem::take(&mut touched);
                    self.cover(&touched);
                    if std::mem::take(&mut lost) {
                        self.catch_up().await;
                    }
                    for path in &touched {
                        read_again(&self.wiring, path, true).await;
                    }
                }
            }
        }
    }

    /// Brings the rows in line with the disk, whatever the watcher missed:
    /// the app was closed, the system lost events, or a past deletion was
    /// refused, a tombstone that could not be written, and its one-shot event
    /// is gone (review of PR #63).
    async fn catch_up(&self) {
        catch_up_entries(&self.wiring, &self.id, &self.path).await;
        let projects = match self
            .wiring
            .service
            .projects_of_watched_directory(&self.id)
            .await
        {
            Ok(projects) => projects,
            Err(e) => {
                warn!("[Watcher] Projects of '{}' not listed: {e}", self.id);
                return;
            }
        };
        let paths = projects
            .iter()
            .map(|project| PathBuf::from(&project.path))
            .collect();
        self.cover(&paths);
        for path in &paths {
            read_again(&self.wiring, path, false).await;
        }
    }

    /// Watches the folders of these projects that hold a file the app reads,
    /// and before those files are read, so that no change falls between.
    /// Watches of vanished folders go first: a renamed folder keeps its inode,
    /// hence its watch.
    fn cover(&self, projects: &BTreeSet<PathBuf>) {
        if RECURSIVE {
            return;
        }
        let Some(watcher) = self.watcher.upgrade() else {
            return;
        };
        let mut watcher = watcher.lock();
        let (present, gone): (Vec<_>, Vec<_>) = projects
            .iter()
            .flat_map(|project| signs::folders(project))
            .partition(|folder| folder.is_dir());
        for folder in gone {
            // Not watched, for most of them.
            let _ = watcher.unwatch(&folder);
        }
        for folder in present {
            if let Err(e) = watcher.watch(&folder, RecursiveMode::NonRecursive) {
                warn!("[Watcher] '{}' is not followed: {e}", folder.display());
            }
        }
    }
}

/// Reads the server of a project from its files again, and tells the pages
/// that show it when its files were `touched` or its server changed. A project
/// nothing identifies any more keeps its server, a manifest half written
/// naming none.
async fn read_again(wiring: &WatcherWiring, path: &Path, touched: bool) {
    let Some(key) = path.to_str() else { return };
    let project = match wiring.service.get_project_by_path(key).await {
        Ok(Some(project)) => project,
        Ok(None) => return,
        Err(e) => {
            warn!("[Watcher] Failed to look up project by path '{key}': {e}");
            return;
        }
    };
    let changed = match identify(wiring, &project).await {
        Ok(changed) => changed,
        Err(e) => {
            warn!("[Watcher] The server of '{key}' was not read: {e}");
            None
        }
    };
    let project = match changed {
        Some(changed) => changed,
        None if touched => project,
        None => return,
    };
    wiring.emitter.emit_serialized(
        events::PROJECT_UPDATED,
        &typed_events::ProjectUpdated { project },
    );
}

async fn identify(wiring: &WatcherWiring, project: &Project) -> Result<Option<Project>> {
    let path = Path::new(&project.path);
    if [project.server, ProjectServer::Custom].contains(&detect(path).await?) {
        return Ok(None);
    }
    let _mode = wiring.mode_lock.lock().await;
    let server = detect(path).await?;
    if server == ProjectServer::Custom {
        return Ok(None);
    }
    let changed = wiring.service.identify_server(&project.id, server).await?;
    if let Some(project) = &changed {
        info!("[Watcher] '{}' is now served as {server:?}", project.name);
        (wiring.server_changed)(project.id.clone()).await;
    }
    Ok(changed)
}

/// Records a deletion the watcher could not perform: the filesystem event
/// is one-shot, so without a durable signal the stale row would keep its
/// identity living, and its deposited pod running, with no dashboard
/// recovery. The startup catch-up retries the deletion (review of PR #63).
async fn record_failed_watcher_deletion(
    wiring: &WatcherWiring,
    project: &Project,
    error: &crate::domain::projects::error::ProjectError,
) {
    let failure: crate::error::AppError =
        crate::domain::services::error::ServiceError::InitFailed(format!(
            "the watched project '{}' could not be deleted: {error}",
            project.name
        ))
        .into();
    // DeletionReplay-scoped: surfaced in EVERY mode, a Native watcher
    // removal failing has no pod retry, and the Container-only filter
    // would hide the stale row until a relaunch replays the deletion
    // (review of PR #63).
    if let Ok(value) = serde_json::to_value(&failure) {
        wiring.project_errors.write().await.insert(
            project.id.clone(),
            super::model::ProjectReconciliationError {
                scope: super::model::ProjectErrorScope::DeletionReplay,
                value,
            },
        );
    }
}

/// A removal can arrive after a directory was recreated. Only a confirmed
/// absence may delete the project, even for an explicit remove event.
async fn handle_fs_event(wiring: &WatcherWiring, watched_dir_id: &str, event: Event) {
    use notify::EventKind;
    let (discover, remove) = match event.kind {
        EventKind::Create(_) => (true, false),
        // A disk that goes away under a watcher is reported as a removal of
        // what it held, marked by the backend. It deletes nothing.
        EventKind::Remove(RemoveKind::Other) if is_unmount(&event) => return,
        EventKind::Remove(_) => (false, true),
        EventKind::Modify(ModifyKind::Name(_)) => (true, true),
        _ => return,
    };
    debug!("[Watcher] Event: {:?} for {:?}", event.kind, event.paths);
    for path in event.paths {
        let Some(key) = path.to_str() else { continue };
        match wiring.service.get_project_by_path(key).await {
            Ok(Some(project)) if remove => {
                if delete_missing(wiring, &project, deleted_from_its_parent).await {
                    (wiring.deleted_cleanup)().await;
                }
            }
            Ok(None) if discover => register_directory(wiring, watched_dir_id, &path).await,
            Ok(_) => {}
            Err(e) => warn!("[Watcher] Failed to look up project by path '{key}': {e}"),
        }
    }
}

/// Whether the backend marked this removal as a file system unmounted: Linux
/// says `unmount`, macOS says `mount` of both ends of a mount.
fn is_unmount(event: &Event) -> bool {
    matches!(event.info(), Some("unmount" | "mount"))
}

async fn register_directory(wiring: &WatcherWiring, watched_dir_id: &str, path: &Path) {
    let Some(request) = discovered(path, watched_dir_id) else {
        return;
    };
    match wiring.service.create_project(request).await {
        Ok(project) => {
            on_project_registered(
                &wiring.pool,
                &project,
                wiring.running_fpm.clone(),
                wiring.caddy_running.clone(),
                &wiring.emitter,
            )
            .await
        }
        Err(e) => warn!(
            "[Watcher] Failed to create project '{}': {e}",
            path.display()
        ),
    }
}

/// Deletes a project `deleted` says is gone from the disk, and answers
/// whether it did.
async fn delete_missing(
    wiring: &WatcherWiring,
    project: &Project,
    deleted: fn(&Path) -> bool,
) -> bool {
    if !deleted(Path::new(&project.path)) {
        return false;
    }
    match wiring.service.delete_project(&project.id).await {
        Ok(()) => {
            wiring.emitter.emit_serialized(
                events::PROJECT_DELETED,
                &typed_events::ProjectDeleted {
                    project_id: project.id.clone(),
                },
            );
            true
        }
        // A concurrent deletion already owns the event and cleanup.
        Err(ProjectError::NotFound(_)) => false,
        Err(e) => {
            error!(
                "[Watcher] Failed to delete vanished project '{}': {e}",
                project.name
            );
            record_failed_watcher_deletion(wiring, project, &e).await;
            false
        }
    }
}

/// Restores watchers for all existing watched directories on startup.
pub async fn restore_watchers_on_startup(
    wiring: WatcherWiring,
    watchers: Arc<RwLock<HashMap<String, WatcherHandle>>>,
) {
    let dirs = match wiring.service.list_watched_directories().await {
        Ok(dirs) => dirs,
        Err(e) => {
            error!(
                "[Watcher] Failed to list watched directories on startup: {}",
                e
            );
            return;
        }
    };

    for WatchedDirectory { id, path, .. } in dirs {
        let path = PathBuf::from(path);
        if !path.exists() {
            warn!(
                "[Watcher] Watched directory no longer exists: {}",
                path.display()
            );
            continue;
        }
        match start_directory_watcher(wiring.clone(), path.clone(), id.clone()) {
            Ok(handle) => {
                watchers.write().await.insert(id, handle);
            }
            Err(e) => {
                warn!(
                    "[Watcher] Failed to restore watcher for '{}': {e}",
                    path.display()
                );
                catch_up_entries(&wiring, &id, &path).await;
            }
        }
    }
}

/// Deletes the rows whose directory is gone and registers the directories
/// that have none.
async fn catch_up_entries(wiring: &WatcherWiring, id: &str, path: &Path) {
    let projects = match wiring.service.projects_of_watched_directory(id).await {
        Ok(projects) => projects,
        Err(e) => {
            warn!("[Watcher] Projects of '{}' not listed: {e}", path.display());
            return;
        }
    };
    let mut deleted = false;
    for project in projects {
        deleted |= delete_missing(wiring, &project, deleted_while_away).await;
    }
    if deleted {
        (wiring.deleted_cleanup)().await;
    }

    // Nothing to discover on a disk that is not mounted.
    if !path.exists() {
        return;
    }
    match wiring.service.scan_directory_for_projects(id, path).await {
        Ok(projects) if !projects.is_empty() => {
            info!("[Watcher] Found {} new projects", projects.len());
            on_projects_registered_batch(
                &wiring.pool,
                &projects,
                wiring.caddy_running.clone(),
                &wiring.emitter,
            )
            .await;
        }
        Ok(_) => {}
        Err(e) => error!("[Watcher] Failed to scan '{}': {e}", path.display()),
    }
}

#[cfg(test)]
mod tests;
