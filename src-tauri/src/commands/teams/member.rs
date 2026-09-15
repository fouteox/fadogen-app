//! Tauri commands for team member management.

use super::{maybe_broadcast, maybe_publish_tombstone, service_and_key, service_with_key};
use crate::AppState;
use crate::commands::provisioning::spawn_pending_rotations;
use crate::domain::teams::model::{TeamMember, TeamRole};
use crate::error::Result;
use tauri::{AppHandle, State};

/// Removes a member from a team.
#[tauri::command]
#[specta::specta]
pub async fn remove_member(
    team_id: String,
    public_key: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<()> {
    let (service, secret_key) = service_and_key(&state)?;
    let update = service.remove_member(&team_id, &public_key).await?;
    let broadcast = maybe_broadcast(&state, &team_id, Some(update.blob)).await;
    // Tombstone so the removed member can authenticate their eviction.
    maybe_publish_tombstone(
        &state,
        &team_id,
        update.tombstone,
        &update.removed_signing_identity,
    )
    .await;
    // The removal flagged every exposed (provisioned) server for SSH-key
    // rotation; kick off the background tasks (each single-flighted, resumable),
    // even when no peer can receive the removal.
    spawn_pending_rotations(&app, &team_id, &secret_key).await;
    broadcast
}

/// Updates a member's role.
#[tauri::command]
#[specta::specta]
pub async fn update_member_role(
    team_id: String,
    public_key: String,
    role: TeamRole,
    state: State<'_, AppState>,
) -> Result<TeamMember> {
    let service = service_with_key(&state)?;
    let (member, blob_update) = service
        .update_member_role(&team_id, &public_key, role)
        .await?;
    maybe_broadcast(&state, &team_id, Some(blob_update)).await?;
    Ok(member)
}

/// Updates a member's name and role.
#[tauri::command]
#[specta::specta]
pub async fn update_member(
    team_id: String,
    public_key: String,
    name: String,
    role: TeamRole,
    state: State<'_, AppState>,
) -> Result<TeamMember> {
    let service = service_with_key(&state)?;
    let (member, blob_update) = service
        .update_member(&team_id, &public_key, &name, role)
        .await?;
    maybe_broadcast(&state, &team_id, Some(blob_update)).await?;
    Ok(member)
}
