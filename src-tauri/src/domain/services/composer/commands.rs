//! Tauri commands for Composer management.

use super::download::{download_composer_internal, fetch_metadata};
use super::model::ComposerInfo;
use crate::error::Result;
use crate::infrastructure::{db, paths};
use crate::AppState;
use tauri::{AppHandle, State};

/// Gets Composer info (version, update availability).
#[tauri::command]
pub async fn get_composer_info(
    state: State<'_, AppState>,
    check_updates: Option<bool>,
) -> Result<ComposerInfo> {
    let installed_version = db::get_installed_composer_version(&state.db).await?;
    let phar_exists = paths::composer_phar_path()?.exists();

    let is_installed = installed_version.is_some() && phar_exists;

    // Only fetch metadata if requested and installed
    let (latest_version, update_available) = if check_updates.unwrap_or(false) && is_installed {
        match fetch_metadata().await {
            Ok(meta) => {
                let update = installed_version
                    .as_ref()
                    .map(|v| v != &meta.latest)
                    .unwrap_or(false);
                (Some(meta.latest), update)
            }
            Err(_) => (None, false),
        }
    } else {
        (None, false)
    };

    Ok(ComposerInfo {
        version: installed_version.unwrap_or_default(),
        is_installed,
        latest_version,
        update_available,
    })
}

/// Updates Composer to the latest version.
#[tauri::command]
pub async fn update_composer(app: AppHandle, state: State<'_, AppState>) -> Result<()> {
    download_composer_internal(&app, &state.db).await
}
