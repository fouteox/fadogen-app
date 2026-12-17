//! Tauri commands for settings management.

use tauri::State;

use crate::AppState;
use crate::error::Result;

use crate::domain::settings::model::{Settings, SettingsUpdate};
use crate::domain::settings::repository;

/// Gets all application settings.
#[tauri::command]
#[specta::specta]
pub async fn get_settings(state: State<'_, AppState>) -> Result<Settings> {
    Ok(repository::get_settings(&state.db).await?)
}

/// Updates application settings with partial data.
#[tauri::command]
#[specta::specta]
pub async fn update_settings(
    updates: SettingsUpdate,
    state: State<'_, AppState>,
) -> Result<Settings> {
    let _guard = if updates.onboarding_completed == Some(true) {
        Some(crate::domain::blob::recovery::begin(&state.db).await?)
    } else {
        None
    };
    Ok(repository::update_settings(&state.db, updates).await?)
}
