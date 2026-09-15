//! Tauri commands for datastore services.

use log::info;
use serde::Serialize;
use tauri::State;

use crate::AppState;
use crate::domain::services::datastore::model::{
    AvailableServiceVersion, ServiceCredentials, ServiceType, ServiceVersionInfo, ServicesMetadata,
};
use crate::domain::services::datastore::ports;
use crate::domain::services::datastore::ports::PortValidation;
use crate::error::Result;

/// Map of service-id → serialized startup error, returned by
/// [`get_datastore_startup_errors`].
///
/// Stored at runtime as `HashMap<String, serde_json::Value>` (we can't store
/// `AppError` directly because it isn't `Clone`), but exposed to TypeScript
/// as `Record<string, AppError>` to match what the runtime actually
/// serializes into each slot. The transparent wrapper means the JSON shape
/// is identical to the inner map.
#[derive(Serialize, specta::Type)]
#[serde(transparent)]
pub struct StartupErrorMap(
    #[specta(type = std::collections::HashMap<String, crate::error::AppError>)]
    std::collections::HashMap<String, serde_json::Value>,
);

/// Lists all installed services with their status.
#[tauri::command]
#[specta::specta]
pub async fn list_services(
    state: State<'_, AppState>,
    check_updates: Option<bool>,
) -> Result<Vec<ServiceVersionInfo>> {
    let metadata = if check_updates.unwrap_or(false) {
        state.datastore.service.refresh_metadata().await.ok()
    } else {
        state
            .datastore
            .service
            .metadata_cache()
            .read()
            .await
            .clone()
    };

    Ok(state
        .datastore
        .service
        .list_services(metadata.as_ref())
        .await?)
}

/// Lists databases only.
#[tauri::command]
#[specta::specta]
pub async fn list_databases(
    state: State<'_, AppState>,
    check_updates: Option<bool>,
) -> Result<Vec<ServiceVersionInfo>> {
    let all = list_services(state, check_updates).await?;
    Ok(all
        .into_iter()
        .filter(|s| s.service_type.is_database())
        .collect())
}

/// Lists caches only.
#[tauri::command]
#[specta::specta]
pub async fn list_caches(
    state: State<'_, AppState>,
    check_updates: Option<bool>,
) -> Result<Vec<ServiceVersionInfo>> {
    let all = list_services(state, check_updates).await?;
    Ok(all
        .into_iter()
        .filter(|s| s.service_type.is_cache())
        .collect())
}

/// Gets available service versions from the server.
#[tauri::command]
#[specta::specta]
pub async fn get_available_services(
    state: State<'_, AppState>,
) -> Result<Vec<AvailableServiceVersion>> {
    let metadata = state.datastore.service.refresh_metadata().await?;
    Ok(state
        .datastore
        .service
        .get_available_services(&metadata)
        .await?)
}

/// Refreshes services metadata from the server.
#[tauri::command]
#[specta::specta]
pub async fn refresh_services_metadata(state: State<'_, AppState>) -> Result<ServicesMetadata> {
    info!("[Services] Refreshing metadata...");
    let metadata = state.datastore.service.refresh_metadata().await?;
    info!(
        "[Services] Metadata refreshed: {} service types",
        metadata.len()
    );
    Ok(metadata)
}

/// Downloads and installs a service version.
#[tauri::command]
#[specta::specta]
pub async fn install_service(
    service_type: ServiceType,
    major: String,
    port: u16,
    auto_start: bool,
    state: State<'_, AppState>,
) -> Result<ServiceVersionInfo> {
    Ok(state
        .datastore
        .service
        .install_service(&state.emitter, service_type, &major, port, auto_start)
        .await?)
}

/// Updates a service to the latest published version and archive.
#[tauri::command]
#[specta::specta]
pub async fn update_service(id: String, state: State<'_, AppState>) -> Result<ServiceVersionInfo> {
    Ok(state
        .datastore
        .service
        .update_service(&state.emitter, &id)
        .await?)
}

/// Removes a service version.
#[tauri::command]
#[specta::specta]
pub async fn remove_service(
    id: String,
    delete_data: bool,
    state: State<'_, AppState>,
) -> Result<()> {
    if state
        .generating_project
        .load(std::sync::atomic::Ordering::Relaxed)
    {
        return Err(crate::domain::services::error::ServiceError::InvalidInput(
            "Cannot remove a service while a project is being generated".into(),
        )
        .into());
    }
    Ok(state
        .datastore
        .service
        .remove_service(&id, delete_data)
        .await?)
}

/// Starts a service.
#[tauri::command]
#[specta::specta]
pub async fn start_service(id: String, state: State<'_, AppState>) -> Result<()> {
    Ok(state
        .datastore
        .service
        .start_service(&state.emitter, &id)
        .await?)
}

/// Stops a service.
#[tauri::command]
#[specta::specta]
pub async fn stop_service(id: String, state: State<'_, AppState>) -> Result<()> {
    if state
        .generating_project
        .load(std::sync::atomic::Ordering::Relaxed)
    {
        return Err(crate::domain::services::error::ServiceError::InvalidInput(
            "Cannot stop a service while a project is being generated".into(),
        )
        .into());
    }
    Ok(state.datastore.service.stop_service(&id).await?)
}

/// Restarts a service.
#[tauri::command]
#[specta::specta]
pub async fn restart_service(id: String, state: State<'_, AppState>) -> Result<()> {
    Ok(state
        .datastore
        .service
        .restart_service(&state.emitter, &id)
        .await?)
}

/// Updates service configuration (port, auto_start).
#[tauri::command]
#[specta::specta]
pub async fn update_service_config(
    id: String,
    port: u16,
    auto_start: bool,
    state: State<'_, AppState>,
) -> Result<()> {
    Ok(state
        .datastore
        .service
        .update_config(&state.emitter, &id, port, auto_start)
        .await?)
}

/// Validates a port for a service.
#[tauri::command]
#[specta::specta]
pub async fn validate_service_port(
    port: u16,
    exclude_service_id: Option<String>,
    state: State<'_, AppState>,
) -> Result<PortValidation> {
    Ok(ports::validate_port(&state.db, port, exclude_service_id.as_deref()).await?)
}

/// Suggests the next available port for a service type.
#[tauri::command]
#[specta::specta]
pub async fn suggest_service_port(
    service_type: ServiceType,
    state: State<'_, AppState>,
) -> Result<u16> {
    Ok(ports::suggest_port(&state.db, service_type).await?)
}

/// Gets logs for a service.
#[tauri::command]
#[specta::specta]
pub fn get_service_logs(id: String, state: State<'_, AppState>) -> Vec<String> {
    state.datastore.service.get_logs(&id)
}

/// Clears logs for a service.
#[tauri::command]
#[specta::specta]
pub fn clear_service_logs(id: String, state: State<'_, AppState>) {
    state.datastore.service.clear_logs(&id);
}

/// Gets startup errors for datastore services.
#[tauri::command]
#[specta::specta]
pub async fn get_datastore_startup_errors(state: State<'_, AppState>) -> Result<StartupErrorMap> {
    Ok(StartupErrorMap(
        state.datastore.startup_errors.read().await.clone(),
    ))
}

/// Clears startup error for a specific service.
#[tauri::command]
#[specta::specta]
pub async fn clear_datastore_startup_error(id: String, state: State<'_, AppState>) -> Result<()> {
    state.datastore.startup_errors.write().await.remove(&id);
    Ok(())
}

/// Returns default credentials for a service.
#[tauri::command]
#[specta::specta]
pub async fn get_service_credentials(
    id: String,
    state: State<'_, AppState>,
) -> Result<ServiceCredentials> {
    Ok(state.datastore.service.get_credentials(&id).await?)
}
