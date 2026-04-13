//! Tauri commands for Bun management.

use crate::AppState;
use crate::domain::services::bun::download::{BunCompanion, remove_bun_internal};
use crate::domain::services::core::companion::{self, CompanionToolInfo};
use crate::error::Result;
use tauri::State;

/// Returns Bun info (installed version, update availability).
#[tauri::command]
#[specta::specta]
pub async fn get_bun_info(
    state: State<'_, AppState>,
    check_updates: Option<bool>,
) -> Result<CompanionToolInfo> {
    let companion = BunCompanion::new(state.db.clone(), state.bun.metadata.clone());
    Ok(companion::companion_info(&companion, check_updates.unwrap_or(false)).await?)
}

/// Installs or updates Bun.
#[tauri::command]
#[specta::specta]
pub async fn install_bun(state: State<'_, AppState>) -> Result<()> {
    let companion = BunCompanion::new(state.db.clone(), state.bun.metadata.clone());
    Ok(companion::install_or_update(&companion, &state.emitter).await?)
}

/// Removes Bun installation.
#[tauri::command]
#[specta::specta]
pub async fn remove_bun(state: State<'_, AppState>) -> Result<()> {
    Ok(remove_bun_internal(&state.db).await?)
}
