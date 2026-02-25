//! Tauri commands for blob management.

use crate::AppState;
use crate::error::Result;
use crate::infra::error::InfraError;
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;

use crate::domain::blob::model::UserBlob;
use crate::domain::blob::service;
use crate::domain::identity::error::IdentityError;

/// Creates a new empty user blob.
#[tauri::command]
#[specta::specta]
pub async fn create_user_blob(public_key: String, state: State<'_, AppState>) -> Result<()> {
    Ok(service::create_user_blob(&public_key, &state.db).await?)
}

/// Returns the user blob.
#[tauri::command]
#[specta::specta]
pub async fn get_user_blob(state: State<'_, AppState>) -> Result<UserBlob> {
    Ok(service::get_user_blob(&state.db).await?)
}

/// Updates the user blob.
#[tauri::command]
#[specta::specta]
pub async fn update_user_blob(blob: UserBlob, state: State<'_, AppState>) -> Result<()> {
    Ok(service::update_user_blob(&blob, &state.db).await?)
}

/// Checks if a user blob exists.
#[tauri::command]
#[specta::specta]
pub async fn has_user_blob(state: State<'_, AppState>) -> Result<bool> {
    Ok(service::has_user_blob(&state.db).await?)
}

/// Imports a user blob from a local file, then subscribes to all imported teams.
#[tauri::command]
#[specta::specta]
pub async fn import_user_blob_from_file(
    file_path: String,
    state: State<'_, AppState>,
) -> Result<UserBlob> {
    let blob = service::import_user_blob_from_file(&file_path, &state.db).await?;

    log::info!(
        "[Blob] Imported user blob: {} team(s), {} device(s), personal_blob_version={}",
        blob.local_teams.len(),
        blob.device_node_ids.len(),
        blob.personal_blob_version
    );

    if let Ok(secret_key) = crate::domain::identity::service::require_private_key()
        && let Some(sync) = state.sync.read().await.as_ref()
    {
        if let Err(e) = sync
            .reconnect_personal_topic(&state.emitter, &state.db, &secret_key)
            .await
        {
            log::warn!("[Sync] Failed to reconnect personal topic: {}", e);
        }
        if let Err(e) = sync
            .subscribe_all_teams(&state.emitter, &state.db, &secret_key)
            .await
        {
            log::warn!("[Sync] Failed to subscribe imported teams: {}", e);
        }
    }

    Ok(blob)
}

/// Opens a file picker dialog to select a .spin file.
#[tauri::command]
#[specta::specta]
pub async fn pick_blob_file(app: AppHandle) -> Result<Option<String>> {
    let file = tokio::task::spawn_blocking(move || {
        app.dialog()
            .file()
            .add_filter("Spin", &["spin"])
            .blocking_pick_file()
    })
    .await
    .map_err(|e| IdentityError::Blob(format!("Dialog task failed: {}", e)))?;

    Ok(file
        .and_then(|f: tauri_plugin_dialog::FilePath| f.as_path().map(|p| p.display().to_string())))
}

/// Exports the user blob to a user-chosen .spin file.
#[tauri::command]
#[specta::specta]
pub async fn export_user_blob(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<Option<String>> {
    let json_content = service::prepare_export_blob(&state.db).await?;

    let file_path = tokio::task::spawn_blocking({
        let app = app.clone();
        move || {
            app.dialog()
                .file()
                .add_filter("Spin User", &["spin"])
                .set_file_name("user.spin")
                .blocking_save_file()
        }
    })
    .await
    .map_err(|e| IdentityError::Blob(format!("Dialog task failed: {}", e)))?;

    if let Some(path) = file_path {
        let dest = path
            .as_path()
            .ok_or_else(|| InfraError::Path("Invalid save path".into()))?;
        tokio::fs::write(dest, json_content).await?;
        return Ok(Some(dest.display().to_string()));
    }

    Ok(None)
}
