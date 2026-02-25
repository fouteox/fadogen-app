//! Tauri commands for Bun management.

use crate::AppState;
use crate::domain::services::bun::download::remove_bun_internal;
use crate::domain::services::bun::model::BunInfo;
use crate::error::Result;
use crate::infra::download::DownloadProgress;
use crate::progress_fn;
use tauri::State;

/// Gets Bun info (version, update availability).
#[tauri::command]
#[specta::specta]
pub async fn get_bun_info(
    state: State<'_, AppState>,
    check_updates: Option<bool>,
) -> Result<BunInfo> {
    Ok(state
        .node
        .service
        .get_bun_info(check_updates.unwrap_or(false))
        .await?)
}

/// Installs or updates Bun to the latest version.
#[tauri::command]
#[specta::specta]
pub async fn install_bun(
    on_progress: tauri::ipc::Channel<DownloadProgress>,
    state: State<'_, AppState>,
) -> Result<()> {
    Ok(state
        .node
        .service
        .download_or_update_bun(&state.emitter, progress_fn!(on_progress))
        .await?)
}

/// Removes Bun installation.
#[tauri::command]
#[specta::specta]
pub async fn remove_bun(state: State<'_, AppState>) -> Result<()> {
    Ok(remove_bun_internal(&state.db).await?)
}
