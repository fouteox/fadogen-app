//! Tauri commands for personal GitHub token management.

use crate::AppState;
use crate::commands::teams::maybe_broadcast_personal;
use crate::domain::github::service;
use crate::error::Result;
use tauri::State;

#[tauri::command]
#[specta::specta]
pub async fn save_github_token(token: String, state: State<'_, AppState>) -> Result<()> {
    service::save_token(&token).await?;
    maybe_broadcast_personal(&state).await;
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn get_github_token() -> Result<Option<String>> {
    Ok(service::get_token().await?)
}

#[tauri::command]
#[specta::specta]
pub async fn has_github_token() -> Result<bool> {
    Ok(service::has_token().await?)
}

#[tauri::command]
#[specta::specta]
pub async fn delete_github_token(state: State<'_, AppState>) -> Result<()> {
    service::delete_token().await?;
    maybe_broadcast_personal(&state).await;
    Ok(())
}
