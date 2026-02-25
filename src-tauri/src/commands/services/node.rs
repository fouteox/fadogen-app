//! Tauri commands for Node.js management.

use crate::AppState;
use crate::domain::services::node::download::fetch_metadata;
use crate::domain::services::node::model::NodeVersion;
use crate::domain::services::node::repository as node_repo;
use crate::domain::services::node::service;
use crate::error::Result;
use crate::infra::download::DownloadProgress;
use crate::progress_fn;
use crate::shared::constants::events;
use crate::shared::events as typed_events;
use tauri::State;

/// Lists all Node.js versions with their status.
#[tauri::command]
#[specta::specta]
pub async fn list_node_versions(
    state: State<'_, AppState>,
    check_updates: Option<bool>,
) -> Result<Vec<NodeVersion>> {
    Ok(state
        .node
        .service
        .list_versions(check_updates.unwrap_or(false))
        .await?)
}

/// Gets the current default Node.js version.
#[tauri::command]
#[specta::specta]
pub async fn get_default_node_version(state: State<'_, AppState>) -> Result<String> {
    Ok(node_repo::get_default_node_version(&state.db).await?)
}

/// Sets the default Node.js version.
#[tauri::command]
#[specta::specta]
pub async fn set_default_node_version(major: String, state: State<'_, AppState>) -> Result<()> {
    Ok(state.node.service.set_default(&major).await?)
}

/// Downloads and installs a Node.js version.
#[tauri::command]
#[specta::specta]
pub async fn download_node_version(
    major: String,
    on_progress: tauri::ipc::Channel<DownloadProgress>,
    state: State<'_, AppState>,
) -> Result<()> {
    Ok(state
        .node
        .service
        .download_version(&state.emitter, progress_fn!(on_progress), &major)
        .await?)
}

/// Updates an installed Node.js version to the latest patch.
#[tauri::command]
#[specta::specta]
pub async fn update_node_version(
    major: String,
    on_progress: tauri::ipc::Channel<DownloadProgress>,
    state: State<'_, AppState>,
) -> Result<()> {
    Ok(state
        .node
        .service
        .update_version(&state.emitter, progress_fn!(on_progress), &major)
        .await?)
}

/// Removes an installed Node.js version.
#[tauri::command]
#[specta::specta]
pub async fn remove_node_version(major: String, state: State<'_, AppState>) -> Result<()> {
    let updated_projects = state.node.service.remove_version(&major).await?;

    for project in updated_projects {
        state.emitter.emit_serialized(
            events::PROJECT_UPDATED,
            &typed_events::ProjectUpdated { project },
        );
    }

    Ok(())
}

/// Gets available Node.js versions from the server.
#[tauri::command]
#[specta::specta]
pub async fn get_available_node_versions() -> Result<Vec<String>> {
    let metadata = fetch_metadata().await?;
    Ok(service::filter_available_versions(&metadata))
}
