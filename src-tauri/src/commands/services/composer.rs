//! Tauri commands for Composer management.

use crate::AppState;
use crate::domain::services::composer::model::ComposerInfo;
use crate::error::Result;
use crate::infra::download::DownloadProgress;
use crate::progress_fn;
use tauri::State;

/// Gets Composer info (version, update availability).
#[tauri::command]
#[specta::specta]
pub async fn get_composer_info(
    state: State<'_, AppState>,
    check_updates: Option<bool>,
) -> Result<ComposerInfo> {
    Ok(state
        .php
        .service
        .get_composer_info(check_updates.unwrap_or(false))
        .await?)
}

/// Updates Composer to the latest version.
#[tauri::command]
#[specta::specta]
pub async fn update_composer(
    on_progress: tauri::ipc::Channel<DownloadProgress>,
    state: State<'_, AppState>,
) -> Result<()> {
    Ok(state
        .php
        .service
        .download_or_update_composer(&state.emitter, progress_fn!(on_progress))
        .await?)
}
