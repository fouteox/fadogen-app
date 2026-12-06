//! Directory watching for auto-discovery of projects.

use super::error::ProjectError;
use super::model::{CreateProjectRequest, Project};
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

/// Handles filesystem events from the watcher.
async fn handle_fs_event(wiring: &WatcherWiring, watched_dir_id: &str, event: Event) {
    let WatcherWiring {
        emitter,
        service,
        pool,
        running_fpm,
        caddy_running,
        deleted_cleanup,
        project_errors: _,
    } = wiring;
    debug!("[Watcher] Event: {:?} for {:?}", event.kind, event.paths);

    match event.kind {
        notify::EventKind::Create(_) => {
            for path in event.paths {
                if path.is_dir() {
                    let name = match path.file_name().and_then(|n| n.to_str()) {
                        Some(n) => n.to_string(),
                        None => continue,
                    };

                    // Skip hidden directories
                    if name.starts_with('.') {
                        continue;
                    }

                    let path_str = path.display().to_string();

                    // Skip if already exists
                    match service.get_project_by_path(&path_str).await {
                        Ok(Some(_)) => continue,
                        Err(e) => {
                            warn!("[Watcher] Failed to check existing project: {}", e);
                            continue;
                        }
                        Ok(None) => {}
                    }

                    // Create project
                    let request = CreateProjectRequest {
                        name: name.clone(),
                        path: path_str,
                        watched_directory_id: Some(watched_dir_id.to_string()),
                        // A project the watcher discovers is born native:
                        // the Container mode is always a deliberate gesture
                        // (ADR 0025).
                        mode: crate::domain::projects::DevMode::Native,
                        container_born_on: false,
                        octane: false,
                    };

                    match service.create_project(request).await {
                        Ok(project) => {
                            on_project_registered(
                                pool,
                                &project,
                                running_fpm.clone(),
                                caddy_running.clone(),
                                emitter,
                            )
                            .await;
                        }
                        Err(e) => {
                            warn!("[Watcher] Failed to create project '{}': {}", name, e);
                        }
                    }
                }
            }
        }
        notify::EventKind::Remove(_) => {
            for path in event.paths {
                let path_str = path.display().to_string();

                let project = match service.get_project_by_path(&path_str).await {
                    Ok(Some(p)) => p,
                    Ok(None) => continue,
                    Err(e) => {
                        warn!(
                            "[Watcher] Failed to find project by path '{}': {}",
                            path_str, e
                        );
                        continue;
                    }
                };

                match service.delete_project(&project.id).await {
                    Ok(()) => {}
                    // Already gone: an explicit or bootstrap deletion won
                    // the race, completion, not failure (review of
                    // PR #63).
                    Err(ProjectError::NotFound(_)) => continue,
                    Err(e) => {
                        error!(
                            "[Watcher] Failed to delete project '{}': {}",
                            project.name, e
                        );
                        record_failed_watcher_deletion(wiring, &project, &e).await;
                        continue;
                    }
                }

                emitter.emit_serialized(
                    events::PROJECT_DELETED,
                    &typed_events::ProjectDeleted {
                        project_id: project.id.clone(),
                    },
                );

                // In Container mode the deleted project's Units go now, or
                // its pod would keep running, hold its port and come back
                // at every Machine boot (review of PR #63).
                deleted_cleanup().await;
            }
        }
        notify::EventKind::Modify(ModifyKind::Name(_)) => {
            // Rename events report both old and new paths; check filesystem state to determine action
            for path in event.paths {
                let path_str = path.display().to_string();

                match service.get_project_by_path(&path_str).await {
                    Ok(Some(project)) => {
                        // Project exists at this path but path no longer exists: renamed away
                        if !path.exists() {
                            match service.delete_project(&project.id).await {
                                Ok(()) => {}
                                // Completion by a racing deletion (review
                                // of PR #63).
                                Err(ProjectError::NotFound(_)) => continue,
                                Err(e) => {
                                    error!(
                                        "[Watcher] Failed to delete renamed project '{}': {}",
                                        project.name, e
                                    );
                                    record_failed_watcher_deletion(wiring, &project, &e).await;
                                    continue;
                                }
                            }
                            emitter.emit_serialized(
                                events::PROJECT_DELETED,
                                &typed_events::ProjectDeleted {
                                    project_id: project.id.clone(),
                                },
                            );
                            // Same cleanup as a plain removal: the renamed
                            // project's pod must not survive its row.
                            deleted_cleanup().await;
                            debug!(
                                "[Watcher] Deleted project '{}' (renamed away)",
                                project.name
                            );
                        }
                    }
                    Err(e) => {
                        // A lookup failure must not be misread as "no project here"
                        // and turned into a spurious create.
                        warn!("[Watcher] Failed to look up project by path '{path_str}': {e}");
                        continue;
                    }
                    Ok(None) => {
                        if path.is_dir() {
                            // Directory exists but no project: renamed here
                            let name = match path.file_name().and_then(|n| n.to_str()) {
                                Some(n) if !n.starts_with('.') => n.to_string(),
                                _ => continue,
                            };

                            let request = CreateProjectRequest {
                                name: name.clone(),
                                path: path_str,
                                watched_directory_id: Some(watched_dir_id.to_string()),
                                // A project the watcher discovers is born
                                // native: the Container mode is always a
                                // deliberate gesture (ADR 0025).
                                mode: crate::domain::projects::DevMode::Native,
                                container_born_on: false,
                                octane: false,
                            };

                            match service.create_project(request).await {
                                Ok(project) => {
                                    on_project_registered(
                                        pool,
                                        &project,
                                        running_fpm.clone(),
                                        caddy_running.clone(),
                                        emitter,
                                    )
                                    .await;
                                    debug!(
                                        "[Watcher] Created project '{}' (renamed here)",
                                        project.name
                                    );
                                }
                                Err(e) => {
                                    warn!("[Watcher] Failed to create project '{}': {}", name, e)
                                }
                            }
                        }
                    }
                }
            }
        }
        _ => {}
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

    for dir in dirs {
        if !Path::new(&dir.path).exists() {
            warn!("[Watcher] Watched directory no longer exists: {}", dir.path);
            continue;
        }

        match start_directory_watcher(wiring.clone(), PathBuf::from(&dir.path), dir.id.clone()) {
            Ok(handle) => {
                let mut watchers_map = watchers.write().await;
                watchers_map.insert(dir.id, handle);
            }
            Err(e) => {
                warn!(
                    "[Watcher] Failed to restore watcher for '{}': {}",
                    dir.path, e
                );
            }
        }
    }

    // Scan for projects created while app was closed
    // Catch-up for deletions the watcher missed, the app was closed, or a
    // past deletion was refused (a tombstone that could not be written) and
    // its one-shot event is gone: a watched row whose directory no longer
    // exists is deleted now, exactly like a live removal (review of
    // PR #63).
    let mut caught_up_deletion = false;
    for dir in wiring
        .service
        .list_watched_directories()
        .await
        .unwrap_or_default()
    {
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
            // Only a CONFIRMED NotFound deletes: a transient metadata
            // failure (permissions, I/O) also makes `exists()` read false,
            // and deleting on it would destroy a living project's row
            // (review of PR #63).
            match std::fs::metadata(&project.path) {
                Ok(_) => continue,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    warn!(
                        "[Watcher] Path of '{}' unreadable, deletion skipped: {e}",
                        project.name
                    );
                    continue;
                }
            }
            match wiring.service.delete_project(&project.id).await {
                Ok(()) => {
                    wiring.emitter.emit_serialized(
                        events::PROJECT_DELETED,
                        &typed_events::ProjectDeleted {
                            project_id: project.id.clone(),
                        },
                    );
                    caught_up_deletion = true;
                    info!(
                        "[Watcher] Deleted project '{}' (directory gone while closed)",
                        project.name
                    );
                }
                // Already gone: the bootstrap's own missing-project pass
                // runs concurrently and can win the race, completion, not
                // failure (review of PR #63).
                Err(crate::domain::projects::error::ProjectError::NotFound(_)) => {}
                Err(e) => {
                    error!(
                        "[Watcher] Failed to delete vanished project '{}': {}",
                        project.name, e
                    );
                    record_failed_watcher_deletion(&wiring, &project, &e).await;
                }
            }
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
