//! Directory watching for auto-discovery of projects.

use super::model::CreateProjectRequest;
use super::service::ProjectService;
use crate::domain::services::caddy;
use crate::error::{AppError, Result};
use crate::AppState;

use futures::StreamExt;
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
            if let Ok(event) = result {
                handle_fs_event(&app, &dir_id, event).await;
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
                    if let Ok(Some(_)) = service.get_project_by_path(&path_str).await {
                        continue;
                    }

                    // Create project
                    let request = CreateProjectRequest {
                        name,
                        path: path_str,
                        watched_directory_id: Some(watched_dir_id.to_string()),
                    };

                    if let Ok(project) = service.create_project(request).await {
                        // Reconcile Caddy
                        let _ = caddy::reconcile_and_reload_project(
                            app,
                            &state.db,
                            &project.id,
                            state.running_caddy.clone(),
                        )
                        .await;

                        // Emit event to frontend
                        let _ = app.emit("project-created", &project);
                    }
                }
            }
        }
        notify::EventKind::Remove(_) => {
            for path in event.paths {
                let path_str = path.display().to_string();

                // Find and delete project by path
                if let Ok(Some(project)) = service.get_project_by_path(&path_str).await {
                    // Remove Caddyfile first
                    let _ = caddy::remove_project_caddyfile(&project.name);

                    // Delete from DB
                    let _ = service.delete_project(&project.id).await;

                    // Emit event to frontend
                    let _ = app.emit("project-deleted", &project.id);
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

    if let Ok(dirs) = service.list_watched_directories().await {
        for dir in dirs {
            if Path::new(&dir.path).exists() {
                if let Ok(handle) =
                    start_directory_watcher(app.clone(), PathBuf::from(&dir.path), dir.id.clone())
                {
                    let mut watchers_map = watchers.write().await;
                    watchers_map.insert(dir.id, handle);
                }
            }
        }
    }
}
