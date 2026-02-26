//! Tauri commands for Node.js management.

use crate::AppState;
use crate::domain::services::core::versioned_runtime;
use crate::domain::services::node::model::NodeVersion;
use crate::error::Result;
use crate::runtime_commands;
use crate::shared::constants::events;
use crate::shared::events as typed_events;
use tauri::State;

runtime_commands!(node, node, NodeVersion);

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

/// Sets the default Node.js version.
#[tauri::command]
#[specta::specta]
pub async fn set_default_node_version(major: String, state: State<'_, AppState>) -> Result<()> {
    Ok(state.node.service.set_default(&major).await?)
}
