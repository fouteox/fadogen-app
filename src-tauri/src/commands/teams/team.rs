//! Tauri commands for team CRUD operations.

use super::{maybe_broadcast, service_and_key, service_with_key};
use crate::AppState;
use crate::domain::teams::model::Team;
use crate::domain::teams::service::TeamService;
use crate::error::Result;
use tauri::State;

/// Creates a new team with the given name and optional description.
#[tauri::command]
#[specta::specta]
pub async fn create_team(
    name: String,
    description: Option<String>,
    state: State<'_, AppState>,
) -> Result<Team> {
    let settings = crate::domain::settings::repository::get_settings(&state.db).await?;
    let (service, secret_key) = service_and_key(&state)?;

    let (team, topic_id) = service
        .create_team(&name, description.as_deref(), settings.user_name.as_deref())
        .await?;

    if let Some(sync) = state.sync.read().await.as_ref()
        && let Err(e) = sync
            .on_team_joined(
                &state.emitter,
                &state.db,
                &team.id,
                &topic_id,
                1,
                &secret_key,
            )
            .await
    {
        log::warn!("[Sync] Failed to sync new team {}: {}", team.id, e);
    }

    Ok(team)
}

/// Lists all teams.
#[tauri::command]
#[specta::specta]
pub async fn list_teams(state: State<'_, AppState>) -> Result<Vec<Team>> {
    let service = service_with_key(&state)?;
    Ok(service.list_teams().await?)
}

/// Gets a team by ID.
#[tauri::command]
#[specta::specta]
pub async fn get_team(id: String, state: State<'_, AppState>) -> Result<Team> {
    let service = service_with_key(&state)?;
    Ok(service.get_team(&id).await?)
}

/// Updates a team's name and description.
#[tauri::command]
#[specta::specta]
pub async fn update_team(
    id: String,
    name: String,
    description: Option<String>,
    state: State<'_, AppState>,
) -> Result<Team> {
    let service = service_with_key(&state)?;
    let (team, blob_update) = service
        .update_team(&id, &name, description.as_deref())
        .await?;
    if blob_update.is_some() {
        log::info!("[Teams] Team {} update broadcast to peers via P2P", id);
    }
    maybe_broadcast(&state, &id, blob_update).await?;
    Ok(team)
}

/// Clears the team's credential-rotation flag after an admin has rotated the
/// exposed tokens / keys (the counterpart to the flag raised on member removal).
#[tauri::command]
#[specta::specta]
pub async fn acknowledge_credential_rotation(
    team_id: String,
    state: State<'_, AppState>,
) -> Result<()> {
    let service = service_with_key(&state)?;
    let blob_update = service.acknowledge_credential_rotation(&team_id).await?;
    maybe_broadcast(&state, &team_id, Some(blob_update)).await?;
    Ok(())
}

/// Resolves the current team from persisted selection, with fallback to the first team.
#[tauri::command]
#[specta::specta]
pub async fn resolve_current_team(state: State<'_, AppState>) -> Result<Option<Team>> {
    let service = service_with_key(&state)?;
    Ok(service.resolve_current_team().await?)
}

/// Persists the selected team ID.
#[tauri::command]
#[specta::specta]
pub async fn select_team(id: String, state: State<'_, AppState>) -> Result<()> {
    let service = TeamService::new(state.db.clone());
    Ok(service.select_team(&id).await?)
}

/// Deletes a team by ID.
#[tauri::command]
#[specta::specta]
pub async fn delete_team(id: String, state: State<'_, AppState>) -> Result<()> {
    let secret_key = crate::domain::identity::service::require_private_key()?;
    let service = TeamService::new(state.db.clone());
    // Checked before leaving the topic, which still announces the tombstones this device owes.
    service.ensure_deletable(&id).await?;
    if let Some(sync) = state.sync.read().await.as_ref()
        && let Err(e) = sync.on_team_left(&state.db, &id, &secret_key).await
    {
        log::warn!("[Sync] Failed to sync team removal {}: {}", id, e);
    }

    service.delete_team(&id).await?;

    Ok(())
}
