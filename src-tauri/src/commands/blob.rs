//! Tauri commands for blob management.

use crate::AppState;
use crate::error::Result;
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;

use crate::domain::blob::model::UserBlob;
use crate::domain::blob::service;
use crate::domain::identity::error::IdentityError;

/// Creates a new empty user blob.
#[tauri::command]
#[specta::specta]
pub async fn create_user_blob(public_key: String, state: State<'_, AppState>) -> Result<()> {
    let _guard = crate::domain::blob::recovery::begin(&state.db).await?;
    let key = crate::domain::identity::service::require_private_key()?;
    if crate::domain::identity::service::derive_public_key(&key)? != public_key {
        return Err(IdentityError::Identity("Identity changed during setup".into()).into());
    }
    if crate::domain::settings::repository::get_settings(&state.db)
        .await?
        .onboarding_completed
        && service::has_user_blob(&state.db).await?
    {
        // A duplicate completion must never overwrite a recovered profile.
        service::get_user_blob(&state.db).await?;
        return Ok(());
    }
    Ok(service::create_user_blob(&public_key, &state.db).await?)
}

/// Returns the user blob.
#[tauri::command]
#[specta::specta]
pub async fn get_user_blob(state: State<'_, AppState>) -> Result<UserBlob> {
    Ok(service::get_user_blob(&state.db).await?.for_webview())
}

/// Updates the user blob.
#[tauri::command]
#[specta::specta]
pub async fn update_user_blob(blob: UserBlob, state: State<'_, AppState>) -> Result<()> {
    let _guard = crate::domain::blob::recovery::begin(&state.db).await?;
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
    use age::secrecy::ExposeSecret;
    let key = state.recovery.take().ok_or_else(|| {
        IdentityError::Identity("Recovery expired. Submit the recovery phrase again.".into())
    })?;
    let blob =
        service::import_user_blob_from_file(&file_path, key.expose_secret(), &state.db).await?;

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

    Ok(blob.for_webview())
}

/// Opens a file picker dialog to select a .fadogen file.
#[tauri::command]
#[specta::specta]
pub async fn pick_blob_file(app: AppHandle) -> Result<Option<String>> {
    let file = tokio::task::spawn_blocking(move || {
        app.dialog()
            .file()
            .add_filter("Fadogen", &["fadogen"])
            .blocking_pick_file()
    })
    .await
    .map_err(|e| IdentityError::Blob(format!("Dialog task failed: {}", e)))?;

    Ok(file
        .and_then(|f: tauri_plugin_dialog::FilePath| f.as_path().map(|p| p.display().to_string())))
}

/// Exports the user blob to a user-chosen .fadogen file.
#[tauri::command]
#[specta::specta]
pub async fn export_user_blob(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<Option<String>> {
    let json_content = {
        let _guard = crate::domain::blob::recovery::begin(&state.db).await?;
        service::prepare_export_blob(&state.db).await?
    };

    super::save_text_file(app, "Fadogen User", "fadogen", "user.fadogen", json_content).await
}
