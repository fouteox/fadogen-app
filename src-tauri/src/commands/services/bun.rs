//! Tauri commands for Bun management.

use crate::AppState;
use crate::companion_commands;
use crate::domain::services::bun::download::remove_bun_internal;
use crate::domain::services::core::companion::CompanionToolInfo;
use crate::error::Result;
use tauri::State;

companion_commands!(bun, node, get_bun_info, download_or_update_bun);

/// Removes Bun installation.
#[tauri::command]
#[specta::specta]
pub async fn remove_bun(state: State<'_, AppState>) -> Result<()> {
    Ok(remove_bun_internal(&state.db).await?)
}
