//! Directory watching for auto-discovery of projects.

use super::error::ProjectError;
use super::model::CreateProjectRequest;
use super::service::{ProjectService, on_project_registered, on_projects_registered_batch};
use crate::domain::services::caddy::RunningCaddy;
use crate::domain::services::php::RunningFpm;

type Result<T> = super::error::Result<T>;
use crate::shared::constants::events;
use crate::shared::event_emitter::EventEmitter;
use crate::shared::events as typed_events;

use log::{debug, error, info, warn};
use notify::{Config, Event, RecommendedWatcher, RecursiveMode, Watcher, event::ModifyKind};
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

/// Starts watching a directory for new subdirectories.
#[expect(
    clippy::too_many_arguments,
    reason = "plain pass-through of the watcher's wiring"
)]
pub fn start_directory_watcher(
    emitter: EventEmitter,
    service: ProjectService,
    pool: SqlitePool,
    running_fpm: Arc<RwLock<HashMap<String, RunningFpm>>>,
    caddy_running: Arc<RwLock<Option<RunningCaddy>>>,
    deleted_cleanup: DeletedProjectCleanup,
    path: PathBuf,
    watched_dir_id: String,
) -> Result<WatcherHandle> {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<notify::Result<Event>>();

    let mut watcher = RecommendedWatcher::new(
        move |result| {
            let _ = tx.send(result);
        },
        Config::default(),
    )
    .map_err(|e| ProjectError::WatcherError(e.to_string()))?;

    // Watch non-recursively (only first level subdirectories)
    watcher
        .watch(&path, RecursiveMode::NonRecursive)
        .map_err(|e| ProjectError::WatcherError(e.to_string()))?;

    // Spawn async task to handle events
    tokio::spawn(async move {
        while let Some(result) = rx.recv().await {
            match result {
                Ok(event) => {
                    handle_fs_event(
                        &emitter,
                        &service,
                        &pool,
                        &running_fpm,
                        &caddy_running,
                        &deleted_cleanup,
                        &watched_dir_id,
                        event,
                    )
                    .await
                }
                Err(e) => warn!("[Watcher] Filesystem event error: {}", e),
            }
        }
    });

    Ok(WatcherHandle { _watcher: watcher })
}

/// Handles filesystem events from the watcher.
#[expect(
    clippy::too_many_arguments,
    reason = "plain pass-through of the watcher's wiring"
)]
async fn handle_fs_event(
    emitter: &EventEmitter,
    service: &ProjectService,
    pool: &SqlitePool,
    running_fpm: &Arc<RwLock<HashMap<String, RunningFpm>>>,
    caddy_running: &Arc<RwLock<Option<RunningCaddy>>>,
    deleted_cleanup: &DeletedProjectCleanup,
    watched_dir_id: &str,
    event: Event,
) {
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
                        container_born_on: false,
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

                if let Err(e) = service.delete_project(&project.id).await {
                    error!(
                        "[Watcher] Failed to delete project '{}': {}",
                        project.name, e
                    );
                    continue;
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
                            if let Err(e) = service.delete_project(&project.id).await {
                                error!(
                                    "[Watcher] Failed to delete renamed project '{}': {}",
                                    project.name, e
                                );
                                continue;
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
                                container_born_on: false,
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
    emitter: &EventEmitter,
    service: &ProjectService,
    pool: &SqlitePool,
    running_fpm: Arc<RwLock<HashMap<String, RunningFpm>>>,
    caddy_running: Arc<RwLock<Option<RunningCaddy>>>,
    deleted_cleanup: DeletedProjectCleanup,
    watchers: Arc<RwLock<HashMap<String, WatcherHandle>>>,
) {
    let dirs = match service.list_watched_directories().await {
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

        match start_directory_watcher(
            emitter.clone(),
            service.clone(),
            pool.clone(),
            running_fpm.clone(),
            caddy_running.clone(),
            deleted_cleanup.clone(),
            PathBuf::from(&dir.path),
            dir.id.clone(),
        ) {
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
    match service.scan_all_watched_directories().await {
        Ok(projects) if !projects.is_empty() => {
            info!("[Watcher] Found {} new projects on startup", projects.len());
            on_projects_registered_batch(pool, &projects, caddy_running.clone(), emitter).await;
        }
        Ok(_) => {}
        Err(e) => error!("[Watcher] Failed to scan on startup: {}", e),
    }
}
