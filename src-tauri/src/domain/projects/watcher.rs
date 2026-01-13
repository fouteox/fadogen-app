//! Directory watching for auto-discovery of projects.

use super::model::CreateProjectRequest;
use super::service::ProjectService;
use crate::domain::services::caddy;
use crate::error::{AppError, Result};
use crate::AppState;

use futures::StreamExt;
use log::{debug, error, warn};
use notify::{Config, Event, RecommendedWatcher, RecursiveMode, Watcher};
use sqlx::SqlitePool;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::RwLock;

/// Holds a directory watcher. The watcher stops when this is dropped.
pub struct WatcherHandle {
    _watcher: RecommendedWatcher,
}

/// Starts watching a directory for new subdirectories.
pub fn start_directory_watcher(
    app_handle: AppHandle,
    path: PathBuf,
    watched_dir_id: String,
) -> Result<WatcherHandle> {
    let (tx, mut rx) = futures::channel::mpsc::unbounded::<notify::Result<Event>>();

    let mut watcher = RecommendedWatcher::new(
        move |result| {
            let _ = tx.unbounded_send(result);
        },
        Config::default(),
    )
    .map_err(|e| AppError::WatcherError(e.to_string()))?;

    // Watch non-recursively (only first level subdirectories)
    watcher
        .watch(&path, RecursiveMode::NonRecursive)
        .map_err(|e| AppError::WatcherError(e.to_string()))?;

    // Spawn async task to handle events
    let app = app_handle.clone();
    let dir_id = watched_dir_id.clone();
    tauri::async_runtime::spawn(async move {
        while let Some(result) = rx.next().await {
            match result {
                Ok(event) => handle_fs_event(&app, &dir_id, event).await,
                Err(e) => warn!("[Watcher] Filesystem event error: {}", e),
            }
        }
    });

    Ok(WatcherHandle { _watcher: watcher })
}

/// Handles filesystem events from the watcher.
async fn handle_fs_event(app: &AppHandle, watched_dir_id: &str, event: Event) {
    let state = app.state::<AppState>();
    let service = ProjectService::new(state.db.clone());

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
                            // Reconcile Caddy
                            if let Err(e) = caddy::reconcile_and_reload_project(
                                &state.db,
                                &project.id,
                                state.running_caddy.clone(),
                            )
                            .await
                            {
                                warn!(
                                    "[Watcher] Failed to configure Caddy for project '{}': {}",
                                    project.name, e
                                );
                            }

                            // Emit event to frontend
                            if let Err(e) = app.emit("project-created", &project) {
                                debug!("[Watcher] Failed to emit project-created event: {}", e);
                            }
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

                // Find and delete project by path
                match service.get_project_by_path(&path_str).await {
                    Ok(Some(project)) => {
                        // Remove Caddyfile first
                        if let Err(e) = caddy::remove_project_caddyfile(&project.name) {
                            warn!(
                                "[Watcher] Failed to remove Caddyfile for '{}': {}",
                                project.name, e
                            );
                        }

                        // Delete from DB
                        if let Err(e) = service.delete_project(&project.id).await {
                            error!(
                                "[Watcher] Failed to delete project '{}' from DB: {}",
                                project.name, e
                            );
                        }

                        // Emit event to frontend
                        if let Err(e) = app.emit("project-deleted", &project.id) {
                            debug!("[Watcher] Failed to emit project-deleted event: {}", e);
                        }
                    }
                    Ok(None) => {}
                    Err(e) => {
                        warn!("[Watcher] Failed to find project by path '{}': {}", path_str, e);
                    }
                }
            }
        }
        _ => {}
    }
}

/// Restores watchers for all existing watched directories on startup.
pub async fn restore_watchers_on_startup(
    app: &AppHandle,
    pool: &SqlitePool,
    watchers: Arc<RwLock<HashMap<String, WatcherHandle>>>,
) {
    let service = ProjectService::new(pool.clone());

    let dirs = match service.list_watched_directories().await {
        Ok(dirs) => dirs,
        Err(e) => {
            error!("[Watcher] Failed to list watched directories on startup: {}", e);
            return;
        }
    };

    for dir in dirs {
        if !Path::new(&dir.path).exists() {
            warn!("[Watcher] Watched directory no longer exists: {}", dir.path);
            continue;
        }

        match start_directory_watcher(app.clone(), PathBuf::from(&dir.path), dir.id.clone()) {
            Ok(handle) => {
                let mut watchers_map = watchers.write().await;
                watchers_map.insert(dir.id, handle);
            }
            Err(e) => {
                warn!("[Watcher] Failed to restore watcher for '{}': {}", dir.path, e);
            }
        }
    }
}
