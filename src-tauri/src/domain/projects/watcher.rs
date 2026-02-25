//! Directory watching for auto-discovery of projects.

use super::error::ProjectError;
use super::model::CreateProjectRequest;
use super::service::{ProjectService, reconcile_caddy_if_native};
use crate::domain::services::caddy::RunningCaddy;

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

/// Starts watching a directory for new subdirectories.
pub fn start_directory_watcher(
    emitter: EventEmitter,
    service: ProjectService,
    pool: SqlitePool,
    caddy_running: Arc<RwLock<Option<RunningCaddy>>>,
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
                        &caddy_running,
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
async fn handle_fs_event(
    emitter: &EventEmitter,
    service: &ProjectService,
    pool: &SqlitePool,
    caddy_running: &Arc<RwLock<Option<RunningCaddy>>>,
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
                    };

                    match service.create_project(request).await {
                        Ok(project) => {
                            // Reconcile Caddy only in Native mode
                            if let Err(e) =
                                reconcile_caddy_if_native(pool, &project.id, caddy_running.clone())
                                    .await
                            {
                                warn!(
                                    "[Watcher] Failed to configure Caddy for project '{}': {}",
                                    project.name, e
                                );
                            }

                            emitter.emit_serialized(
                                events::PROJECT_CREATED,
                                &typed_events::ProjectCreated { project },
                            );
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
                            debug!(
                                "[Watcher] Deleted project '{}' (renamed away)",
                                project.name
                            );
                        }
                    }
                    Ok(None) | Err(_) => {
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
                            };

                            match service.create_project(request).await {
                                Ok(project) => {
                                    let _ = reconcile_caddy_if_native(
                                        pool,
                                        &project.id,
                                        caddy_running.clone(),
                                    )
                                    .await;
                                    debug!(
                                        "[Watcher] Created project '{}' (renamed here)",
                                        project.name
                                    );
                                    emitter.emit_serialized(
                                        events::PROJECT_CREATED,
                                        &typed_events::ProjectCreated { project },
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
    caddy_running: Arc<RwLock<Option<RunningCaddy>>>,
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
            caddy_running.clone(),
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

            for project in projects {
                let _ = reconcile_caddy_if_native(pool, &project.id, caddy_running.clone()).await;
                emitter.emit_serialized(
                    events::PROJECT_CREATED,
                    &typed_events::ProjectCreated { project },
                );
            }
        }
        Ok(_) => {}
        Err(e) => error!("[Watcher] Failed to scan on startup: {}", e),
    }
}
