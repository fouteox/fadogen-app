//! Tauri commands for project management.

use crate::AppState;
use crate::domain::projects::error::ProjectError;
use crate::domain::projects::model::VERSION_DEFAULT;
use crate::domain::projects::model::{Project, WatchedDirectory};
use crate::domain::projects::service::reconcile_caddy_if_native;
use crate::domain::projects::watcher::start_directory_watcher;
use crate::domain::services::php;
use crate::domain::settings::{model::DevMode, repository::get_dev_mode};
use crate::error::Result;
use crate::shared::constants::events;
use crate::shared::events as typed_events;

use log::warn;
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;

/// Opens a directory picker and watches the selected directory.
#[tauri::command]
#[specta::specta]
pub async fn pick_and_watch_directory(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<WatchedDirectory> {
    let file_path = app
        .dialog()
        .file()
        .blocking_pick_folder()
        .ok_or_else(|| ProjectError::WatcherError("No folder selected".into()))?;

    let folder_path = file_path
        .as_path()
        .ok_or_else(|| ProjectError::WatcherError("Cannot convert file path".into()))?;
    let folder_path = folder_path.to_path_buf();
    let path_str = folder_path.display().to_string();

    let watched_dir = state
        .projects
        .service
        .create_watched_directory(&path_str)
        .await?;

    let projects = state
        .projects
        .service
        .scan_directory_for_projects(&watched_dir.id, &folder_path)
        .await?;

    for project in &projects {
        if let Err(e) =
            reconcile_caddy_if_native(&state.db, &project.id, state.caddy.running.clone()).await
        {
            warn!(
                "[Projects] Failed to configure Caddy for project '{}': {}",
                project.name, e
            );
        }
        state.emitter.emit_serialized(
            events::PROJECT_CREATED,
            &typed_events::ProjectCreated {
                project: project.clone(),
            },
        );
    }

    let handle = start_directory_watcher(
        state.emitter.clone(),
        state.projects.service.clone(),
        state.db.clone(),
        state.caddy.running.clone(),
        folder_path,
        watched_dir.id.clone(),
    )?;
    {
        let mut watchers = state.projects.directory_watchers.write().await;
        watchers.insert(watched_dir.id.clone(), handle);
    }

    Ok(watched_dir)
}

/// Lists all watched directories.
#[tauri::command]
#[specta::specta]
pub async fn list_watched_directories(state: State<'_, AppState>) -> Result<Vec<WatchedDirectory>> {
    Ok(state.projects.service.list_watched_directories().await?)
}

/// Removes a watched directory and its projects.
#[tauri::command]
#[specta::specta]
pub async fn remove_watched_directory(id: String, state: State<'_, AppState>) -> Result<()> {
    {
        let mut watchers = state.projects.directory_watchers.write().await;
        watchers.remove(&id);
    }

    let deleted_project_ids = state.projects.service.delete_watched_directory(&id).await?;

    for project_id in deleted_project_ids {
        state.emitter.emit_serialized(
            events::PROJECT_DELETED,
            &typed_events::ProjectDeleted { project_id },
        );
    }

    Ok(())
}

/// Lists all projects.
#[tauri::command]
#[specta::specta]
pub async fn list_projects(state: State<'_, AppState>) -> Result<Vec<Project>> {
    Ok(state.projects.service.list_projects().await?)
}

/// Gets a single project by ID.
#[tauri::command]
#[specta::specta]
pub async fn get_project(id: String, state: State<'_, AppState>) -> Result<Project> {
    Ok(state.projects.service.get_project(&id).await?)
}

/// Updates a project's PHP version and/or Node.js version.
#[tauri::command]
#[specta::specta]
pub async fn update_project(
    id: String,
    php_version: Option<String>,
    node_version: Option<String>,
    state: State<'_, AppState>,
) -> Result<Project> {
    let mut project = state.projects.service.get_project(&id).await?;

    if let Some(ref version) = php_version {
        project = state
            .projects
            .service
            .update_project_php_version(&id, version)
            .await?;

        let mode = get_dev_mode(&state.db).await.unwrap_or_default();
        if mode == DevMode::Native && version != VERSION_DEFAULT {
            php::start_fpm_internal(version, state.php.running_fpm.clone()).await?;
        }

        if let Err(e) = reconcile_caddy_if_native(&state.db, &id, state.caddy.running.clone()).await
        {
            warn!(
                "[Projects] Failed to update Caddy config for project '{}': {}",
                project.name, e
            );
        }
    }

    if let Some(ref version) = node_version {
        project = state
            .projects
            .service
            .update_project_node_version(&id, version)
            .await?;
    }

    if (php_version.is_some() || node_version.is_some())
        && let Err(e) = crate::domain::projects::versions_file::write_tool_versions_file(
            std::path::Path::new(&project.path),
            &project.php_version,
            &project.node_version,
        )
    {
        warn!(
            "[Projects] Failed to write .tool-versions file for project '{}': {}",
            project.name, e
        );
    }

    Ok(project)
}

/// Deletes a project.
#[tauri::command]
#[specta::specta]
pub async fn delete_project(id: String, state: State<'_, AppState>) -> Result<()> {
    Ok(state.projects.service.delete_project(&id).await?)
}

/// Checks if a project name is available in the given watched directory.
#[tauri::command]
#[specta::specta]
pub async fn check_project_name_available(
    watched_directory_id: String,
    project_name: String,
    state: State<'_, AppState>,
) -> Result<bool> {
    Ok(state
        .projects
        .service
        .check_project_name_available(&watched_directory_id, &project_name)
        .await?)
}
