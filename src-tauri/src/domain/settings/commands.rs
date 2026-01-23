//! Tauri commands for settings management.

use tauri::State;

use crate::error::Result;
use crate::AppState;

use super::model::{Settings, SettingsUpdate};
use super::repository;

/// Gets all application settings.
#[tauri::command]
pub async fn get_settings(state: State<'_, AppState>) -> Result<Settings> {
    repository::get_settings(&state.db).await
}

/// Updates application settings with partial data.
#[tauri::command]
pub async fn update_settings(
    updates: SettingsUpdate,
    state: State<'_, AppState>,
) -> Result<Settings> {
    repository::update_settings(&state.db, updates).await
}
