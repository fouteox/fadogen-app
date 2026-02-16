//! Tauri commands for team member management.

use super::super::model::{TeamMember, TeamRole};
use super::{maybe_broadcast, service_with_key};
use crate::error::Result;
use crate::AppState;
use tauri::State;

/// Removes a member from a team.
#[tauri::command]
pub async fn remove_member(
    team_id: String,
    public_key: String,
    state: State<'_, AppState>,
) -> Result<()> {
    let service = service_with_key(&state)?;
    let blob_update = service.remove_member(&team_id, &public_key).await?;
    maybe_broadcast(&state, &team_id, Some(blob_update)).await;
    Ok(())
}

/// Updates a member's role.
#[tauri::command]
pub async fn update_member_role(
    team_id: String,
    public_key: String,
    role: String,
    state: State<'_, AppState>,
) -> Result<TeamMember> {
    let service = service_with_key(&state)?;
    let role: TeamRole = role.parse()?;
    let (member, blob_update) = service
        .update_member_role(&team_id, &public_key, role)
        .await?;
    maybe_broadcast(&state, &team_id, Some(blob_update)).await;
    Ok(member)
}

/// Updates a member's name, public key, and role.
#[tauri::command]
pub async fn update_member(
    team_id: String,
    current_public_key: String,
    new_public_key: String,
    name: String,
    role: String,
    state: State<'_, AppState>,
) -> Result<TeamMember> {
    let service = service_with_key(&state)?;
    let role: TeamRole = role.parse()?;
    let (member, blob_update) = service
        .update_member(
            &team_id,
            &current_public_key,
            &new_public_key,
            &name,
            role,
        )
        .await?;
    maybe_broadcast(&state, &team_id, Some(blob_update)).await;
    Ok(member)
}
