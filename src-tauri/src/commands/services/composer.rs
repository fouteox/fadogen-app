//! Tauri commands for Composer management.

use crate::AppState;
use crate::domain::services::core::companion::CompanionToolInfo;
use crate::error::Result;
use tauri::State;

/// Gets Composer info (version, update availability).
#[tauri::command]
#[specta::specta]
pub async fn get_composer_info(
    state: State<'_, AppState>,
    check_updates: Option<bool>,
) -> Result<CompanionToolInfo> {
    Ok(state
        .php
        .service
        .get_composer_info(check_updates.unwrap_or(false))
        .await?)
}

/// Updates Composer to the latest version.
#[tauri::command]
#[specta::specta]
pub async fn update_composer(state: State<'_, AppState>) -> Result<()> {
    Ok(state
        .php
        .service
        .download_or_update_composer(&state.emitter)
        .await?)
}
