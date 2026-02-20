//! Tauri commands for Composer management.

use super::download::{download_composer_internal, fetch_metadata};
use super::model::ComposerInfo;
use super::repository as composer_repo;
use crate::error::Result;
use crate::infrastructure::{cache, paths};
use crate::AppState;
use tauri::{AppHandle, State};

/// Gets Composer info (version, update availability).
#[tauri::command]
pub async fn get_composer_info(
    state: State<'_, AppState>,
    check_updates: Option<bool>,
) -> Result<ComposerInfo> {
    let installed_version = composer_repo::get_installed_composer_version(&state.db).await?;
    let phar_exists = paths::composer_phar_path()?.exists();

    let is_installed = installed_version.is_some() && phar_exists;

    // Get metadata (force refresh if check_updates=true)
    let (latest_version, update_available) = if is_installed {
        let cached_meta = cache::get_or_fetch(
            &state.node.composer_metadata,
            check_updates.unwrap_or(false),
            fetch_metadata,
            "Composer",
        )
        .await;

        if let Some(meta) = cached_meta {
            let update = installed_version
                .as_ref()
                .map(|v| v != &meta.latest)
                .unwrap_or(false);
            (Some(meta.latest), update)
        } else {
            (None, false)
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
