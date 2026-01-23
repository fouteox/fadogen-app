//! Tauri commands for blob management.

use crate::domain::teams::service::TeamService;
use crate::error::Result;
use crate::AppState;
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;

use super::metadata::{BlobMetadata, BlobSyncUpdate};
use super::model::UserBlob;
use super::{repository, service};

/// Creates a new empty user blob and default team.
#[tauri::command]
pub async fn create_user_blob(
    public_key: String,
    user_name: String,
    state: State<'_, AppState>,
) -> Result<()> {
    service::create_user_blob(&public_key)?;

    // Créer la team par défaut avec le nom de l'utilisateur comme admin
    let team_service = TeamService::new(state.db.clone());
    team_service
        .create_team("Mon équipe", None, Some(&user_name))
        .await?;

    Ok(())
}

/// Returns the user blob.
#[tauri::command]
pub fn get_user_blob() -> Result<UserBlob> {
    service::get_user_blob()
}

/// Updates the user blob.
#[tauri::command]
pub fn update_user_blob(blob: UserBlob) -> Result<()> {
    service::update_user_blob(&blob)
}

/// Checks if a user blob exists.
#[tauri::command]
pub fn has_user_blob() -> Result<bool> {
    service::has_user_blob()
}

/// Imports a user blob from a remote URL.
/// Also restores local teams from the blob.
#[tauri::command]
pub async fn import_user_blob_from_url(
    url: String,
    user_name: Option<String>,
    state: State<'_, AppState>,
) -> Result<UserBlob> {
    service::import_user_blob_from_url(&url, user_name.as_deref(), &state.db).await
}

/// Imports a user blob from a local file.
/// Also restores local teams from the blob.
#[tauri::command]
pub async fn import_user_blob_from_file(
    file_path: String,
    user_name: Option<String>,
    state: State<'_, AppState>,
) -> Result<UserBlob> {
    service::import_user_blob_from_file(&file_path, user_name.as_deref(), &state.db).await
}

/// Opens a file picker dialog to select a .spin file.
/// Returns the file path if a file was selected, None if cancelled.
#[tauri::command]
pub async fn pick_blob_file(app: AppHandle) -> Result<Option<String>> {
    let file = app
        .dialog()
        .file()
        .add_filter("Spin", &["spin"])
        .blocking_pick_file();

    Ok(file.and_then(|f| f.as_path().map(|p| p.display().to_string())))
}

/// Exports the user blob to a user-chosen .spin file.
/// Returns the chosen path if successful, None if cancelled.
/// Includes local teams in the export for backup.
#[tauri::command]
pub async fn export_user_blob(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<Option<String>> {
    service::export_user_blob(&app, &state.db).await
}

// ============================================================================
// BLOB SYNC METADATA COMMANDS
// ============================================================================

/// Gets blob sync metadata.
#[tauri::command]
pub async fn get_blob_sync_status(state: State<'_, crate::AppState>) -> Result<BlobMetadata> {
    repository::get_blob_metadata(&state.db).await
}

/// Sets the blob sync URL.
#[tauri::command]
pub async fn set_blob_sync_url(
    url: Option<String>,
    state: State<'_, crate::AppState>,
) -> Result<BlobMetadata> {
    repository::set_blob_sync_url(&state.db, url.as_deref()).await
}

/// Updates blob sync metadata after successful sync.
#[tauri::command]
pub async fn update_blob_sync_metadata(
    update: BlobSyncUpdate,
    state: State<'_, crate::AppState>,
) -> Result<BlobMetadata> {
    repository::update_blob_sync_metadata(&state.db, update).await
}
