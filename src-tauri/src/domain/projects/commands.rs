//! Tauri commands for project management.

use super::model::{Project, WatchedDirectory};
use super::service::ProjectService;
use super::watcher::start_directory_watcher;
use crate::domain::services::{caddy, php};
use crate::error::{AppError, Result};
use crate::AppState;

use log::warn;
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;

/// Opens a directory picker and watches the selected directory.
#[tauri::command]
pub async fn pick_and_watch_directory(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<WatchedDirectory> {
    // Open directory picker
    let file_path = app
        .dialog()
        .file()
        .blocking_pick_folder()
        .ok_or_else(|| {
            AppError::Io(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "No folder selected",
            ))
        })?;

    // Convert FilePath to PathBuf
    let folder_path = file_path
        .as_path()
        .ok_or_else(|| AppError::Io(std::io::Error::other("Cannot convert file path")))?;
    let folder_path = folder_path.to_path_buf();
    let path_str = folder_path.display().to_string();

    let service = ProjectService::new(state.db.clone());

    // Check if already watching this directory (returns existing if found)
    let watched_dir = service.create_watched_directory(&path_str).await?;

    // Scan and create projects for existing subdirectories
    let projects = service
        .scan_directory_for_projects(&watched_dir.id, &folder_path)
        .await?;

    // Reconcile Caddy for each project
    for project in &projects {
        if let Err(e) = caddy::reconcile_and_reload_project(
            &state.db,
            &project.id,
            state.running_caddy.clone(),
        )
        .await
        {
            warn!(
                "[Projects] Failed to configure Caddy for project '{}': {}",
                project.name, e
            );
        }
    }

    // Start watching
    let handle = start_directory_watcher(app.clone(), folder_path, watched_dir.id.clone())?;

    // Store watcher handle
    {
        let mut watchers = state.directory_watchers.write().await;
        watchers.insert(watched_dir.id.clone(), handle);
    }

    Ok(watched_dir)
}

/// Lists all watched directories.
#[tauri::command]
pub async fn list_watched_directories(state: State<'_, AppState>) -> Result<Vec<WatchedDirectory>> {
    let service = ProjectService::new(state.db.clone());
    service.list_watched_directories().await
}

/// Removes a watched directory and its projects.
#[tauri::command]
pub async fn remove_watched_directory(id: String, state: State<'_, AppState>) -> Result<()> {
    let service = ProjectService::new(state.db.clone());

    // Stop watcher
    {
        let mut watchers = state.directory_watchers.write().await;
        watchers.remove(&id);
    }

    // Delete from DB (also removes Caddyfiles)
    service.delete_watched_directory(&id).await
}

/// Lists all projects.
#[tauri::command]
pub async fn list_projects(state: State<'_, AppState>) -> Result<Vec<Project>> {
    let service = ProjectService::new(state.db.clone());
    service.list_projects().await
}

/// Gets a single project by ID.
#[tauri::command]
pub async fn get_project(id: String, state: State<'_, AppState>) -> Result<Project> {
    let service = ProjectService::new(state.db.clone());
    service.get_project(&id).await
}

/// Updates a project's PHP version.
#[tauri::command]
pub async fn update_project(
    id: String,
    php_version: String,
    state: State<'_, AppState>,
) -> Result<Project> {
    let service = ProjectService::new(state.db.clone());
    let project = service.update_project_php_version(&id, &php_version).await?;

    // Start PHP-FPM for the new version if not already running
    php::start_fpm_internal(&php_version, state.running_fpm.clone()).await?;

    // Reconcile Caddyfile and reload Caddy
    if let Err(e) = caddy::reconcile_and_reload_project(
        &state.db,
        &id,
        state.running_caddy.clone(),
    )
    .await
    {
        warn!(
            "[Projects] Failed to update Caddy config for project '{}': {}",
            project.name, e
        );
    }

    Ok(project)
}

/// Deletes a project.
#[tauri::command]
pub async fn delete_project(id: String, state: State<'_, AppState>) -> Result<()> {
    let service = ProjectService::new(state.db.clone());
    service.delete_project(&id).await
}
