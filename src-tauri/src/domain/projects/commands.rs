//! Tauri commands for project management.

use super::model::{Project, WatchedDirectory};
use super::service::reconcile_caddy_if_native;
use super::watcher::start_directory_watcher;
use crate::domain::services::php;
use crate::domain::settings::{model::DevMode, repository::get_dev_mode};
use crate::error::{AppError, Result};
use crate::AppState;

use log::{debug, warn};
use tauri::{AppHandle, Emitter, State};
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

    // Check if already watching this directory (returns existing if found)
    let watched_dir = state.project_service.create_watched_directory(&path_str).await?;

    // Scan and create projects for existing subdirectories
    let projects = state
        .project_service
        .scan_directory_for_projects(&watched_dir.id, &folder_path)
        .await?;

    // Reconcile Caddy and emit events for each project
    for project in &projects {
        if let Err(e) = reconcile_caddy_if_native(
            &state.db,
            &project.id,
            state.caddy.running.clone(),
        )
        .await
        {
            warn!(
                "[Projects] Failed to configure Caddy for project '{}': {}",
                project.name, e
            );
        }
        // Emit event for frontend
        if let Err(e) = app.emit("project-created", project) {
            debug!("[Projects] Failed to emit project-created event: {}", e);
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
    state.project_service.list_watched_directories().await
}

/// Removes a watched directory and its projects.
#[tauri::command]
pub async fn remove_watched_directory(
    app: AppHandle,
    id: String,
    state: State<'_, AppState>,
) -> Result<()> {
    // Stop watcher
    {
        let mut watchers = state.directory_watchers.write().await;
        watchers.remove(&id);
    }

    // Delete from DB (also removes Caddyfiles)
    let deleted_project_ids = state.project_service.delete_watched_directory(&id).await?;

    // Emit events for each deleted project
    for project_id in deleted_project_ids {
        if let Err(e) = app.emit("project-deleted", &project_id) {
            debug!("[Projects] Failed to emit project-deleted event: {}", e);
        }
    }

    Ok(())
}

/// Lists all projects.
#[tauri::command]
pub async fn list_projects(state: State<'_, AppState>) -> Result<Vec<Project>> {
    state.project_service.list_projects().await
}

/// Gets a single project by ID.
#[tauri::command]
pub async fn get_project(id: String, state: State<'_, AppState>) -> Result<Project> {
    state.project_service.get_project(&id).await
}

/// Updates a project's PHP version and/or Node.js version.
#[tauri::command]
pub async fn update_project(
    id: String,
    php_version: Option<String>,
    node_version: Option<String>,
    state: State<'_, AppState>,
) -> Result<Project> {
    let mut project = state.project_service.get_project(&id).await?;

    // Update PHP version if provided
    if let Some(ref version) = php_version {
        project = state.project_service.update_project_php_version(&id, version).await?;

        // Get current dev mode
        let mode = get_dev_mode(&state.db).await.unwrap_or_default();

        // Start PHP-FPM for the new version if not already running (only in Native mode)
        if mode == DevMode::Native && version != "default" {
            php::start_fpm_internal(version, state.running_fpm.clone()).await?;
        }

        // Reconcile Caddyfile and reload Caddy (only in Native mode)
        if let Err(e) = reconcile_caddy_if_native(&state.db, &id, state.caddy.running.clone()).await {
            warn!(
                "[Projects] Failed to update Caddy config for project '{}': {}",
                project.name, e
            );
        }
    }

    // Update Node.js version if provided
    if let Some(ref version) = node_version {
        project = state.project_service.update_project_node_version(&id, version).await?;
    }

    // Write .tool-versions file with current settings
    if php_version.is_some() || node_version.is_some() {
        if let Err(e) = super::versions_file::write_tool_versions_file(
            std::path::Path::new(&project.path),
            &project.php_version,
            &project.node_version,
        ) {
            warn!(
                "[Projects] Failed to write .tool-versions file for project '{}': {}",
                project.name, e
            );
        }
    }

    Ok(project)
}

/// Deletes a project.
#[tauri::command]
pub async fn delete_project(id: String, state: State<'_, AppState>) -> Result<()> {
    state.project_service.delete_project(&id).await
}
