//! Tauri commands for Node.js management.

use std::collections::HashMap;

use crate::AppState;
use crate::domain::services::node::download::{download_node_internal, fetch_metadata};
use crate::domain::services::node::model::NodeVersion;
use crate::domain::services::node::repository as node_repo;
use crate::domain::services::node::service;
use crate::error::Result;
use crate::infra::cache;
use crate::shared::constants::events;
use tauri::State;

/// Lists all Node.js versions with their status.
#[tauri::command]
pub async fn list_node_versions(
    state: State<'_, AppState>,
    check_updates: Option<bool>,
) -> Result<Vec<NodeVersion>> {
    let check = check_updates.unwrap_or(false);

    let metadata = cache::get_or_fetch(&state.node.metadata, check, fetch_metadata, "Node")
        .await
        .unwrap_or_else(|| {
            log::warn!("[Node] No metadata available, listing installed versions only");
            HashMap::new()
        });

    Ok(state.node.service.list_versions(&metadata).await?)
}

/// Gets the current default Node.js version.
#[tauri::command]
pub async fn get_default_node_version(state: State<'_, AppState>) -> Result<String> {
    Ok(node_repo::get_default_node_version(&state.db).await?)
}

/// Sets the default Node.js version.
#[tauri::command]
pub async fn set_default_node_version(major: String, state: State<'_, AppState>) -> Result<()> {
    Ok(state.node.service.set_default(&major).await?)
}

/// Downloads and installs a Node.js version.
#[tauri::command]
pub async fn download_node_version(major: String, state: State<'_, AppState>) -> Result<()> {
    Ok(download_node_internal(&state.emitter, &state.db, &major).await?)
}

/// Updates an installed Node.js version to the latest patch.
#[tauri::command]
pub async fn update_node_version(major: String, state: State<'_, AppState>) -> Result<()> {
    Ok(state
        .node
        .service
        .update_version(&state.emitter, &major)
        .await?)
}

/// Removes an installed Node.js version.
#[tauri::command]
pub async fn remove_node_version(major: String, state: State<'_, AppState>) -> Result<()> {
    let updated_projects = state.node.service.remove_version(&major).await?;

    for project in &updated_projects {
        state
            .emitter
            .emit_serialized(events::PROJECT_UPDATED, project);
    }

    Ok(())
}

/// Gets available Node.js versions from the server.
#[tauri::command]
pub async fn get_available_node_versions() -> Result<Vec<String>> {
    let metadata = fetch_metadata().await?;
    Ok(service::filter_available_versions(&metadata))
}
