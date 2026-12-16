//! Directory watching for auto-discovery of projects.

use super::discovery::{confirmed_missing, discovered};
use super::error::ProjectError;
use super::model::Project;
use super::service::{ProjectService, on_project_registered, on_projects_registered_batch};
use crate::domain::services::caddy::RunningCaddy;
use crate::domain::services::php::RunningFpm;

type Result<T> = super::error::Result<T>;
use crate::shared::constants::events;
use crate::shared::event_emitter::EventEmitter;
use crate::shared::events as typed_events;

use log::{debug, error, info, warn};
use notify::{
    Config, Event, EventKindMask, RecommendedWatcher, RecursiveMode, Watcher, event::ModifyKind,
};
use sqlx::SqlitePool;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::RwLock;

/// Holds a directory watcher. The watcher stops when this is dropped.
pub struct WatcherHandle {
    _watcher: RecommendedWatcher,
}

/// Cleanup the deletion paths run once a project row vanished, wired by the
/// application layer: in Container mode the deleted project's deposited
/// Units are removed, serialized with the mode switches (review of PR #63).
/// The watcher knows nothing about Podman or the mode lock; the closure
/// carries what it needs and surfaces its own failures.
pub type DeletedProjectCleanup =
    Arc<dyn Fn() -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> + Send + Sync>;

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
    /// The per-project reconciliation failures: a deletion the watcher
    /// cannot perform (a refused tombstone) has no caller and no replayed
    /// event. Recorded under the PROJECT, the global sweep slot is
    /// cleared by retries that cannot delete the row, while this entry
    /// survives until the row is actually gone (pruned by the deletion
    /// sweep) and the startup catch-up replays the deletion (review of
    /// PR #63).
    pub project_errors: Arc<RwLock<HashMap<String, super::model::ProjectReconciliationError>>>,
}

/// Starts watching a directory for new subdirectories.
pub fn start_directory_watcher(
    wiring: WatcherWiring,
    path: PathBuf,
    watched_dir_id: String,
) -> Result<WatcherHandle> {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<notify::Result<Event>>();

    // Only the kinds `handle_fs_event` acts on are delivered.
    let kinds = EventKindMask::CREATE | EventKindMask::REMOVE | EventKindMask::MODIFY_NAME;
    let mut watcher = RecommendedWatcher::new(tx, Config::default().with_event_kinds(kinds))
        .map_err(|e| ProjectError::WatcherError(e.to_string()))?;

    // Watch non-recursively (only first level subdirectories)
    watcher
        .watch(&path, RecursiveMode::NonRecursive)
        .map_err(|e| ProjectError::WatcherError(e.to_string()))?;

    // Spawn async task to handle events
    tokio::spawn(async move {
        while let Some(result) = rx.recv().await {
            match result {
                Ok(event) => handle_fs_event(&wiring, &watched_dir_id, event).await,
                Err(e) => warn!("[Watcher] Filesystem event error: {}", e),
            }
        }
    });

    Ok(WatcherHandle { _watcher: watcher })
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
        EventKind::Remove(_) => (false, true),
        EventKind::Modify(ModifyKind::Name(_)) => (true, true),
        _ => return,
    };
    debug!("[Watcher] Event: {:?} for {:?}", event.kind, event.paths);
    for path in event.paths {
        let Some(key) = path.to_str() else { continue };
        match wiring.service.get_project_by_path(key).await {
            Ok(Some(project)) if remove => {
                if delete_missing(wiring, &project).await {
                    (wiring.deleted_cleanup)().await;
                }
            }
            Ok(None) if discover => register_directory(wiring, watched_dir_id, &path).await,
            Ok(_) => {}
            Err(e) => warn!("[Watcher] Failed to look up project by path '{key}': {e}"),
        }
    }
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

async fn delete_missing(wiring: &WatcherWiring, project: &Project) -> bool {
    if !confirmed_missing(Path::new(&project.path)) {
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

    for dir in &dirs {
        if !Path::new(&dir.path).exists() {
            warn!("[Watcher] Watched directory no longer exists: {}", dir.path);
            continue;
        }

        match start_directory_watcher(wiring.clone(), PathBuf::from(&dir.path), dir.id.clone()) {
            Ok(handle) => {
                let mut watchers_map = watchers.write().await;
                watchers_map.insert(dir.id.clone(), handle);
            }
            Err(e) => {
                warn!(
                    "[Watcher] Failed to restore watcher for '{}': {}",
                    dir.path, e
                );
            }
        }
    }

    // Catch-up for deletions the watcher missed, the app was closed, or a
    // past deletion was refused (a tombstone that could not be written) and
    // its one-shot event is gone: a watched row whose directory no longer
    // exists is deleted now, exactly like a live removal (review of
    // PR #63).
    let mut caught_up_deletion = false;
    for dir in dirs {
        if !Path::new(&dir.path).exists() {
            continue;
        }
        let projects = match wiring.service.projects_of_watched_directory(&dir.id).await {
            Ok(projects) => projects,
            Err(e) => {
                warn!("[Watcher] Projects of '{}' not listed: {e}", dir.path);
                continue;
            }
        };
        for project in projects {
            caught_up_deletion |= delete_missing(&wiring, &project).await;
        }
    }
    if caught_up_deletion {
        (wiring.deleted_cleanup)().await;
    }

    match wiring.service.scan_all_watched_directories().await {
        Ok(projects) if !projects.is_empty() => {
            info!("[Watcher] Found {} new projects on startup", projects.len());
            on_projects_registered_batch(
                &wiring.pool,
                &projects,
                wiring.caddy_running.clone(),
                &wiring.emitter,
            )
            .await;
        }
        Ok(_) => {}
        Err(e) => error!("[Watcher] Failed to scan on startup: {}", e),
    }
}

#[cfg(test)]
mod tests;
