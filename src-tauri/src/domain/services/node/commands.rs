//! Tauri commands for Node.js management.

// Minimum supported version (versions before 16 are not available on ARM)
const MIN_SUPPORTED_VERSION: u32 = 16;

use super::download::{
    download_node_internal, fetch_metadata, get_installed_patch_version, remove_node_binaries,
    remove_node_internal,
};
use super::model::NodeVersion;
use crate::error::{AppError, Result};
use crate::infrastructure::{cache, db, paths};
use crate::shared::constants::settings as keys;
use crate::AppState;
use sqlx::SqlitePool;
use tauri::{AppHandle, State};

// ============================================================================
// DATABASE HELPERS
// ============================================================================

async fn set_default_version_in_db(pool: &SqlitePool, major: &str) -> Result<()> {
    sqlx::query("INSERT OR REPLACE INTO settings (key, value) VALUES (?, ?)")
        .bind(keys::NODE_DEFAULT_VERSION)
        .bind(major)
        .execute(pool)
        .await?;
    Ok(())
}

// ============================================================================
// TAURI COMMANDS
// ============================================================================

/// Lists all Node.js versions with their status.
/// If `check_updates` is true, fetches metadata from server to check for updates.
#[tauri::command]
pub async fn list_node_versions(
    state: State<'_, AppState>,
    check_updates: Option<bool>,
) -> Result<Vec<NodeVersion>> {
    let default_version = db::get_default_node_version(&state.db).await?;
    let installed = db::get_installed_node_versions(&state.db).await?;
    let installed_majors: Vec<String> = installed.iter().map(|(m, _)| m.clone()).collect();

    // Get metadata (force refresh if check_updates=true)
    let metadata = cache::get_or_fetch(
        &state.node_metadata,
        check_updates.unwrap_or(false),
        fetch_metadata,
        "Node",
    )
    .await
    .unwrap_or_default();

    let available_versions: Vec<String> = metadata
        .keys()
        .filter(|v| v.parse::<u32>().unwrap_or(0) >= MIN_SUPPORTED_VERSION)
        .cloned()
        .collect();

    // Merge installed + available (deduplicated)
    let mut all_versions: Vec<String> = installed_majors.clone();
    for v in &available_versions {
        if !all_versions.contains(v) {
            all_versions.push(v.clone());
        }
    }
    all_versions.sort_by(|a, b| {
        a.parse::<u32>()
            .unwrap_or(0)
            .cmp(&b.parse::<u32>().unwrap_or(0))
    });

    let mut versions = Vec::new();
    for major in &all_versions {
        let is_installed = installed_majors.contains(major);

        // Get installed and latest patch versions
        let (installed_patch, latest_patch, update_available) = if check_updates.unwrap_or(false)
            && is_installed
        {
            let installed_patch = get_installed_patch_version(major).await;
            let latest_patch = metadata.get(major.as_str()).map(|m| m.latest.clone());
            let update_available = match (&installed_patch, &latest_patch) {
                (Some(i), Some(l)) => cache::is_update_available(i, l),
                _ => false,
            };
            (installed_patch, latest_patch, update_available)
        } else {
            (None, None, false)
        };

        let (is_lts, is_eol) = metadata
            .get(major.as_str())
            .map(|m| (m.is_lts, m.is_eol))
            .unwrap_or((false, false));

        versions.push(NodeVersion {
            major: major.clone(),
            is_default: default_version.as_deref() == Some(major.as_str()),
            is_installed,
            installed_patch,
            latest_patch,
            update_available,
            is_lts,
            is_eol,
        });
    }

    Ok(versions)
}

/// Gets the current default Node.js version.
#[tauri::command]
pub async fn get_default_node_version(state: State<'_, AppState>) -> Result<Option<String>> {
    db::get_default_node_version(&state.db).await
}

/// Sets the default Node.js version.
#[tauri::command]
pub async fn set_default_node_version(major: String, state: State<'_, AppState>) -> Result<()> {
    // Validate against installed versions only
    let node_path = paths::node_binary_path(&major)?;
    if !node_path.exists() {
        return Err(AppError::Download(format!(
            "Node.js {} is not installed",
            major
        )));
    }

    set_default_version_in_db(&state.db, &major).await?;
    paths::set_default_node_marker(&major)?;

    Ok(())
}

// ============================================================================
// NODE.JS DOWNLOAD COMMANDS
// ============================================================================

/// Downloads and installs a Node.js version.
#[tauri::command]
pub async fn download_node_version(
    app: AppHandle,
    major: String,
    state: State<'_, AppState>,
) -> Result<()> {
    download_node_internal(&app, &state.db, &major).await
}

/// Updates an installed Node.js version to the latest patch.
#[tauri::command]
pub async fn update_node_version(
    app: AppHandle,
    major: String,
    state: State<'_, AppState>,
) -> Result<()> {
    // Verify version exists in API metadata
    let metadata = fetch_metadata().await?;
    if !metadata.contains_key(&major) {
        return Err(AppError::InvalidInput(format!(
            "Node.js {} is not available",
            major
        )));
    }

    // Remove old binaries (keep DB entry)
    remove_node_binaries(&major).await?;

    // Unregister to allow download_node_internal to work
    db::unregister_node_version(&state.db, &major).await?;

    // Download and re-register
    download_node_internal(&app, &state.db, &major).await
}

/// Removes an installed Node.js version.
#[tauri::command]
pub async fn remove_node_version(major: String, state: State<'_, AppState>) -> Result<()> {
    remove_node_internal(&state.db, &major).await
}

/// Gets available Node.js versions from the server.
#[tauri::command]
pub async fn get_available_node_versions() -> Result<Vec<String>> {
    let metadata = fetch_metadata().await?;
    let versions: Vec<String> = metadata
        .into_keys()
        .filter(|v| v.parse::<u32>().unwrap_or(0) >= MIN_SUPPORTED_VERSION)
        .collect();
    Ok(versions)
}
