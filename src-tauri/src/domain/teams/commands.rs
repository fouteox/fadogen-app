//! Tauri commands for team management.

use super::model::{Team, TeamMember, TeamRole};
use super::service::TeamService;
use crate::error::{AppError, Result};
use crate::AppState;
use tauri::{AppHandle, State};

/// Creates a new team with the given name and optional description.
#[tauri::command]
pub async fn create_team(
    name: String,
    description: Option<String>,
    creator_name: Option<String>,
    state: State<'_, AppState>,
) -> Result<Team> {
    let service = TeamService::new(state.db.clone());
    service
        .create_team(&name, description.as_deref(), creator_name.as_deref())
        .await
}

/// Lists all teams.
#[tauri::command]
pub async fn list_teams(state: State<'_, AppState>) -> Result<Vec<Team>> {
    let service = TeamService::new(state.db.clone());
    service.list_teams().await
}

/// Gets a team by ID.
#[tauri::command]
pub async fn get_team(id: String, state: State<'_, AppState>) -> Result<Team> {
    let service = TeamService::new(state.db.clone());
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
    let service = TeamService::new(state.db.clone());
    service.update_team(&id, name, description).await
}

/// Deletes a team by ID.
#[tauri::command]
pub async fn delete_team(id: String, state: State<'_, AppState>) -> Result<()> {
    let service = TeamService::new(state.db.clone());
    service.delete_team(&id).await
}

/// Joins a team by fetching and decrypting its blob from GitHub.
#[tauri::command]
pub async fn join_team(repo_url: String, state: State<'_, AppState>) -> Result<Team> {
    let service = TeamService::new(state.db.clone());
    service.join_team(&repo_url).await
}

/// Synchronizes a synced team from GitHub.
#[tauri::command]
pub async fn sync_team(id: String, state: State<'_, AppState>) -> Result<Team> {
    let service = TeamService::new(state.db.clone());
    service.sync_team(&id).await
}

// =============================================================================
// MEMBER MANAGEMENT
// =============================================================================

/// Parses a role string into TeamRole.
fn parse_role(role: &str) -> Result<TeamRole> {
    match role {
        "admin" => Ok(TeamRole::Admin),
        "member" => Ok(TeamRole::Member),
        _ => Err(AppError::NotAdmin(format!("Invalid role: {}", role))),
    }
}

/// Adds a member to a team.
#[tauri::command]
pub async fn add_member(
    team_id: String,
    public_key: String,
    name: String,
    role: String,
    state: State<'_, AppState>,
) -> Result<TeamMember> {
    let service = TeamService::new(state.db.clone());
    let role = parse_role(&role)?;
    service.add_member(&team_id, &public_key, &name, role).await
}

/// Removes a member from a team.
#[tauri::command]
pub async fn remove_member(
    team_id: String,
    public_key: String,
    state: State<'_, AppState>,
) -> Result<()> {
    let service = TeamService::new(state.db.clone());
    service.remove_member(&team_id, &public_key).await
}

/// Updates a member's role.
#[tauri::command]
pub async fn update_member_role(
    team_id: String,
    public_key: String,
    role: String,
    state: State<'_, AppState>,
) -> Result<TeamMember> {
    let service = TeamService::new(state.db.clone());
    let role = parse_role(&role)?;
    service.update_member_role(&team_id, &public_key, role).await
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
    let service = TeamService::new(state.db.clone());
    let role = parse_role(&role)?;
    service
        .update_member(&team_id, &current_public_key, &new_public_key, &name, role)
        .await
}

// =============================================================================
// IMPORT / EXPORT
// =============================================================================

/// Opens a file picker and joins a team from the selected .spin file.
/// Returns the team if successful, None if cancelled.
#[tauri::command]
pub async fn pick_and_join_team_from_file(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<Option<Team>> {
    let service = TeamService::new(state.db.clone());
    service.pick_and_join_team_from_file(&app).await
}

/// Exports a team blob to a .spin file via save dialog.
/// Returns the chosen path if successful, None if cancelled.
#[tauri::command]
pub async fn export_team_blob(
    id: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<Option<String>> {
    let service = TeamService::new(state.db.clone());
    service.export_team_blob(&id, &app).await
}
