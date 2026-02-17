//! Tauri commands for team CRUD operations.

use super::super::model::Team;
use super::super::service::TeamService;
use super::{maybe_broadcast, maybe_broadcast_personal, service_and_key, service_with_key};
use crate::error::Result;
use crate::AppState;
use tauri::{AppHandle, State};

/// Creates a new team with the given name and optional description.
#[tauri::command]
pub async fn create_team(
    name: String,
    description: Option<String>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<Team> {
    let settings = crate::domain::settings::repository::get_settings(&state.db).await?;
    let (service, secret_key) = service_and_key(&state)?;

    let (team, topic_id) = service
        .create_team(&name, description.as_deref(), settings.user_name.as_deref())
        .await?;

    if let Some(sync) = state.sync.read().await.as_ref() {
        if let Err(e) =
            sync.subscribe_new_team(&app, &state.db, &team.id, &topic_id, 1, &secret_key).await
        {
            log::warn!("[Sync] Failed to subscribe new team {}: {}", team.id, e);
        }
    }
    maybe_broadcast_personal(&state, &secret_key, "create").await;

    Ok(team)
}

/// Lists all teams.
#[tauri::command]
pub async fn list_teams(state: State<'_, AppState>) -> Result<Vec<Team>> {
    let service = service_with_key(&state)?;
    service.list_teams().await
}

/// Gets a team by ID.
#[tauri::command]
pub async fn get_team(id: String, state: State<'_, AppState>) -> Result<Team> {
    let service = service_with_key(&state)?;
    service.get_team(&id).await
}

/// Updates a team's name and description.
#[tauri::command]
pub async fn update_team(
    id: String,
    name: String,
    description: Option<String>,
    state: State<'_, AppState>,
) -> Result<Team> {
    let service = service_with_key(&state)?;
    let (team, blob_update) = service.update_team(&id, &name, description.as_deref()).await?;
    if blob_update.is_some() {
        log::info!("[Teams] Team {} update broadcast to peers via P2P", id);
    }
    maybe_broadcast(&state, &id, blob_update).await;
    Ok(team)
}

/// Resolves the current team from persisted selection, with fallback to the first team.
#[tauri::command]
pub async fn resolve_current_team(state: State<'_, AppState>) -> Result<Option<Team>> {
    let service = service_with_key(&state)?;
    service.resolve_current_team().await
}

/// Persists the selected team ID.
#[tauri::command]
pub async fn select_team(id: String, state: State<'_, AppState>) -> Result<()> {
    let service = TeamService::new(state.db.clone());
    service.select_team(&id).await
}

/// Deletes a team by ID.
#[tauri::command]
pub async fn delete_team(id: String, state: State<'_, AppState>) -> Result<()> {
    if let Some(sync) = state.sync.read().await.as_ref() {
        let _ = sync.unsubscribe_team(&id).await;
    }

    let service = TeamService::new(state.db.clone());
    service.delete_team(&id).await?;

    if let Ok(secret_key) = crate::domain::identity::service::require_private_key() {
        maybe_broadcast_personal(&state, &secret_key, "delete").await;
    }

    Ok(())
}
