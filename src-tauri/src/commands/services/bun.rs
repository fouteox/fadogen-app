//! Tauri commands for Bun management.

use crate::AppState;
use crate::domain::services::bun::download::{
    download_bun_internal, fetch_metadata, remove_bun_internal,
};
use crate::domain::services::bun::model::BunInfo;
use crate::domain::services::bun::repository as bun_repo;
use crate::error::Result;
use crate::infra::{cache, paths};
use tauri::State;

/// Gets Bun info (version, update availability).
#[tauri::command]
pub async fn get_bun_info(
    state: State<'_, AppState>,
    check_updates: Option<bool>,
) -> Result<BunInfo> {
    let installed_version = bun_repo::get_installed_bun_version(&state.db).await?;
    let binary_exists = paths::bun_binary_path()?.exists();

    let is_installed = installed_version.is_some() && binary_exists;

    let (latest_version, update_available) = if is_installed {
        let cached_meta = cache::get_or_fetch(
            &state.node.bun_metadata,
            check_updates.unwrap_or(false),
            fetch_metadata,
            "Bun",
        )
        .await;

        if let Some(meta) = cached_meta {
            let update = installed_version
                .as_ref()
                .map(|v| cache::is_update_available(v, &meta.latest))
                .unwrap_or(false);
            (Some(meta.latest), update)
        } else {
            (None, false)
        }
    } else {
        (None, false)
    };

    Ok(BunInfo {
        version: installed_version.unwrap_or_default(),
        is_installed,
        latest_version,
        update_available,
    })
}

/// Installs or updates Bun to the latest version.
#[tauri::command]
pub async fn install_bun(state: State<'_, AppState>) -> Result<()> {
    Ok(download_bun_internal(&state.emitter, &state.db).await?)
}

/// Removes Bun installation.
#[tauri::command]
pub async fn remove_bun(state: State<'_, AppState>) -> Result<()> {
    Ok(remove_bun_internal(&state.db).await?)
}
