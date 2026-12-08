//! Tauri commands for Vite+ (vp): Node.js and package-manager management.

use crate::domain::services::vp::model::{
    VpComponent, VpEnvList, VpEnvListRemote, VpStatus, VpUpdate,
};
use crate::domain::services::vp::service as vp;
use crate::error::Result;
use crate::state::AppState;
use std::path::PathBuf;
use tauri::State;

/// Installs vp (Vite+) from the release binaries.fadogen.app publishes,
/// which sets itself up and bootstraps Node.js, then starts following its
/// data directory.
#[tauri::command]
#[specta::specta]
pub async fn install_vp(state: State<'_, AppState>) -> Result<()> {
    vp::install(&state.emitter).await?;
    state.vp.ensure_watcher(state.emitter.clone()).await;
    Ok(())
}

/// Upgrades vp to the release binaries.fadogen.app publishes.
#[tauri::command]
#[specta::specta]
pub async fn upgrade_vp(state: State<'_, AppState>) -> Result<()> {
    Ok(vp::upgrade(&state.emitter).await?)
}

/// Removes vp and all related data; the data directory goes with it, so the
/// watcher stops first.
#[tauri::command]
#[specta::specta]
pub async fn remove_vp(state: State<'_, AppState>) -> Result<()> {
    state.vp.watcher.write().await.take();
    Ok(vp::remove().await?)
}

/// Gets the vp installation status (local-only, fast).
#[tauri::command]
#[specta::specta]
pub async fn get_vp_status() -> Result<VpStatus> {
    Ok(vp::get_status().await)
}

/// Checks whether binaries.fadogen.app publishes a newer vp (network-bound).
#[tauri::command]
#[specta::specta]
pub async fn check_vp_update() -> Result<VpUpdate> {
    Ok(vp::check_update().await)
}

/// Lists locally installed Node.js and package-manager versions via vp.
#[tauri::command]
#[specta::specta]
pub async fn vp_env_list() -> Result<VpEnvList> {
    Ok(vp::env_list().await?)
}

/// Lists Node.js and package-manager versions available for install via vp.
#[tauri::command]
#[specta::specta]
pub async fn vp_env_list_remote() -> Result<VpEnvListRemote> {
    Ok(vp::env_list_remote().await?)
}

/// Installs one version of a component via vp.
#[tauri::command]
#[specta::specta]
pub async fn vp_env_install(component: VpComponent, version: String) -> Result<()> {
    Ok(vp::env_install(component, &version).await?)
}

/// Uninstalls one version of a component via vp.
#[tauri::command]
#[specta::specta]
pub async fn vp_env_uninstall(component: VpComponent, version: String) -> Result<()> {
    Ok(vp::env_uninstall(component, &version).await?)
}

/// Replaces an installed version of a component with a newer one via vp.
#[tauri::command]
#[specta::specta]
pub async fn vp_env_update(component: VpComponent, from: String, to: String) -> Result<()> {
    Ok(vp::env_update(component, &from, &to).await?)
}

/// Sets the global default version of a component via vp.
#[tauri::command]
#[specta::specta]
pub async fn vp_env_default(component: VpComponent, version: String) -> Result<()> {
    Ok(vp::env_default(component, &version).await?)
}

/// Clears the global default version of a component via vp.
#[tauri::command]
#[specta::specta]
pub async fn vp_env_unset_default(component: VpComponent) -> Result<()> {
    Ok(vp::env_unset_default(component).await?)
}

/// Pins a Node.js version for a project directory via vp.
#[tauri::command]
#[specta::specta]
pub async fn vp_env_pin(version: String, project_path: String) -> Result<()> {
    Ok(vp::env_pin(version, PathBuf::from(project_path)).await?)
}
