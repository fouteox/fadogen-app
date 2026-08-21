//! Tauri commands for Vite+ (vp) Node.js version management.

use crate::domain::services::vp::model::{VpNodeVersion, VpRemoteVersion, VpStatus, VpUpdate};
use crate::domain::services::vp::service as vp;
use crate::error::Result;
use std::path::PathBuf;

/// Installs vp (Vite+) by downloading from npm and bootstrapping Node.js.
#[tauri::command]
#[specta::specta]
pub async fn install_vp() -> Result<()> {
    Ok(vp::install().await?)
}

/// Upgrades vp to the latest version.
#[tauri::command]
#[specta::specta]
pub async fn upgrade_vp() -> Result<()> {
    Ok(vp::upgrade().await?)
}

/// Removes vp and all related data.
#[tauri::command]
#[specta::specta]
pub async fn remove_vp() -> Result<()> {
    Ok(vp::remove().await?)
}

/// Gets the vp installation status (local-only, fast).
#[tauri::command]
#[specta::specta]
pub async fn get_vp_status() -> Result<VpStatus> {
    Ok(vp::get_status().await)
}

/// Checks whether a newer vp release is available (network-bound).
#[tauri::command]
#[specta::specta]
pub async fn check_vp_update() -> Result<VpUpdate> {
    Ok(vp::check_update().await)
}

/// Lists locally installed Node.js versions via vp.
#[tauri::command]
#[specta::specta]
pub async fn vp_env_list() -> Result<Vec<VpNodeVersion>> {
    Ok(vp::env_list().await?)
}

/// Lists remote Node.js versions available for install via vp.
#[tauri::command]
#[specta::specta]
pub async fn vp_env_list_remote() -> Result<Vec<VpRemoteVersion>> {
    Ok(vp::env_list_remote().await?)
}

/// Installs a Node.js version via vp.
#[tauri::command]
#[specta::specta]
pub async fn vp_env_install(version: String) -> Result<()> {
    Ok(vp::env_install(version).await?)
}

/// Uninstalls a Node.js version via vp.
#[tauri::command]
#[specta::specta]
pub async fn vp_env_uninstall(version: String) -> Result<()> {
    Ok(vp::env_uninstall(version).await?)
}

/// Sets the default Node.js version via vp.
#[tauri::command]
#[specta::specta]
pub async fn vp_env_default(version: String) -> Result<()> {
    Ok(vp::env_default(version).await?)
}

/// Pins a Node.js version for a project directory via vp.
#[tauri::command]
#[specta::specta]
pub async fn vp_env_pin(version: String, project_path: String) -> Result<()> {
    Ok(vp::env_pin(version, PathBuf::from(project_path)).await?)
}
