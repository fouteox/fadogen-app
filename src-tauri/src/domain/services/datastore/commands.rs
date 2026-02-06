//! Tauri commands for datastore services.

use super::model::{
    AvailableServiceVersion, ServiceCredentials, ServiceStatus, ServiceType, ServiceVersion,
    ServiceVersionInfo, ServicesMetadata,
};
// ServiceCategory is used via service_type.category()
use super::ports::PortValidation;
use super::{download, init, manager, ports, repository};
use crate::domain::settings::repository::get_dev_mode;
use crate::domain::settings::DevMode;
use crate::error::{AppError, Result};
use crate::AppState;
use log::{info, warn};
use sqlx::SqlitePool;
use std::str::FromStr;
use tauri::{AppHandle, Emitter, State};

/// Validates that a port can be assigned (not used by another internal service).
/// Does NOT check system port usage - the service will fail at startup if the port is busy.
async fn require_port_assignable(
    db: &SqlitePool,
    port: u16,
    exclude_service_id: Option<&str>,
) -> Result<()> {
    let exclude = exclude_service_id.unwrap_or("");
    if let Some(conflict_id) = ports::find_port_conflict(db, port, exclude).await? {
        return Err(AppError::PortInUse {
            port,
            process_info: format!("service {}", conflict_id),
        });
    }
    Ok(())
}

/// Rejects the operation if Docker mode is active (datastores are managed via docker-compose).
async fn require_native_mode(db: &SqlitePool) -> Result<()> {
    let mode = get_dev_mode(db).await?;
    if mode == DevMode::Docker {
        return Err(AppError::ServiceInitFailed(
            "Databases and caches are not available in Docker mode. Each project manages its own services via docker-compose.".to_string(),
        ));
    }
    Ok(())
}

// ============================================================================
// LIST / INFO COMMANDS
// ============================================================================

/// Lists all installed services with their status.
#[tauri::command]
pub async fn list_services(
    state: State<'_, AppState>,
    check_updates: Option<bool>,
) -> Result<Vec<ServiceVersionInfo>> {
    let services = repository::get_all_services(&state.db).await?;
    let running_ids = manager::get_running_service_ids(state.running_services.clone()).await;

    // Fetch metadata if requested
    let metadata = if check_updates.unwrap_or(false) {
        download::fetch_metadata().await.ok()
    } else {
        state.services_metadata.read().await.clone()
    };

    let mut result = Vec::with_capacity(services.len());

    for service in services {
        let status = if running_ids.contains(&service.id) {
            ServiceStatus::Running
        } else {
            ServiceStatus::Stopped
        };

        let latest = metadata.as_ref().and_then(|m| {
            m.get(service.service_type.as_str())
                .and_then(|versions| versions.get(&service.major))
                .map(|meta| meta.latest.clone())
        });

        result.push(ServiceVersionInfo::from_version(service, status).with_latest(latest));
    }

    Ok(result)
}

/// Lists databases only.
#[tauri::command]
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
pub async fn get_available_services(
    state: State<'_, AppState>,
) -> Result<Vec<AvailableServiceVersion>> {
    let metadata = download::fetch_metadata().await?;

    // Update cache
    *state.services_metadata.write().await = Some(metadata.clone());

    // Get installed service IDs
    let installed = repository::get_all_services(&state.db).await?;
    let installed_ids: std::collections::HashSet<_> =
        installed.iter().map(|s| s.id.clone()).collect();

    let mut result = Vec::new();

    for (type_str, versions) in &metadata {
        if let Ok(service_type) = ServiceType::from_str(type_str) {
            for (major, meta) in versions {
                let id = ServiceVersion::make_id(service_type, major);
                result.push(AvailableServiceVersion {
                    service_type,
                    category: service_type.category(),
                    display_name: service_type.display_name().to_string(),
                    major: major.clone(),
                    latest: meta.latest.clone(),
                    is_installed: installed_ids.contains(&id),
                });
            }
        }
    }

    // Sort by service type then major version
    result.sort_by(|a, b| {
        a.service_type
            .as_str()
            .cmp(b.service_type.as_str())
            .then_with(|| a.major.cmp(&b.major))
    });

    Ok(result)
}

/// Refreshes services metadata from the server.
#[tauri::command]
pub async fn refresh_services_metadata(state: State<'_, AppState>) -> Result<ServicesMetadata> {
    info!("[Services] Refreshing metadata...");
    let metadata = download::fetch_metadata().await?;
    *state.services_metadata.write().await = Some(metadata.clone());
    info!("[Services] Metadata refreshed: {} service types", metadata.len());
    Ok(metadata)
}

// ============================================================================
// INSTALL / UNINSTALL COMMANDS
// ============================================================================

/// Downloads and installs a service version.
#[tauri::command]
pub async fn install_service(
    app: AppHandle,
    service_type: String,
    major: String,
    port: u16,
    auto_start: bool,
    state: State<'_, AppState>,
) -> Result<ServiceVersionInfo> {
    let service_type = ServiceType::from_str(&service_type)
        .map_err(|e| AppError::InvalidInput(e.to_string()))?;

    require_native_mode(&state.db).await?;

    let id = ServiceVersion::make_id(service_type, &major);
    info!("[{}] Installing...", id);

    // Check if already installed
    if repository::is_service_installed(&state.db, service_type, &major).await? {
        return Err(AppError::InvalidInput(format!(
            "{} {} is already installed",
            service_type.display_name(),
            major
        )));
    }

    // Validate port (only checks internal services, not system ports)
    require_port_assignable(&state.db, port, None).await?;

    // Fetch metadata
    let metadata = download::fetch_metadata().await?;
    let version_meta = metadata
        .get(service_type.as_str())
        .and_then(|versions| versions.get(&major))
        .ok_or_else(|| {
            AppError::InvalidInput(format!(
                "{} {} not found in available versions",
                service_type.display_name(),
                major
            ))
        })?;

    // Download and extract
    download::download_service(&app, service_type, &major, version_meta).await?;

    // Initialize data directory
    init::initialize_data_directory(service_type, &major).await?;

    // Register in database
    let mut service = ServiceVersion::new(service_type, &major, &version_meta.latest, port);
    service.auto_start = auto_start;
    repository::register_service(&state.db, &service).await?;

    info!("[{}] Installed successfully", id);

    // Start the service if auto_start is enabled
    let status = if auto_start {
        match manager::start_service(
            &app,
            &state.db,
            &service,
            state.running_services.clone(),
            state.service_logs.clone(),
        )
        .await
        {
            Ok(()) => ServiceStatus::Running,
            Err(e) => {
                warn!("[{}] Auto-start failed: {}", id, e);
                ServiceStatus::Stopped
            }
        }
    } else {
        ServiceStatus::Stopped
    };

    // Emit completion event AFTER auto-start completes
    let _ = app.emit("service-install-complete", &id);

    Ok(ServiceVersionInfo::from_version(service, status))
}

/// Updates a service to the latest patch version.
#[tauri::command]
pub async fn update_service(
    app: AppHandle,
    id: String,
    state: State<'_, AppState>,
) -> Result<ServiceVersionInfo> {
    info!("[{}] Updating...", id);

    require_native_mode(&state.db).await?;

    // Get current service
    let service = repository::get_service(&state.db, &id)
        .await?
        .ok_or_else(|| AppError::ServiceNotFound(id.clone()))?;

    // Check if running
    let was_running =
        manager::is_service_running(&id, state.running_services.clone()).await;

    if was_running {
        manager::stop_service(&id, state.running_services.clone()).await?;
    }

    // Fetch metadata
    let metadata = download::fetch_metadata().await?;
    let version_meta = metadata
        .get(service.service_type.as_str())
        .and_then(|versions| versions.get(&service.major))
        .ok_or_else(|| {
            AppError::InvalidInput(format!(
                "{} {} not found in available versions",
                service.service_type.display_name(),
                service.major
            ))
        })?;

    // Check if update needed
    if version_meta.latest == service.minor {
        info!("[{}] Already up to date", id);
        let status = if was_running {
            ServiceStatus::Running
        } else {
            ServiceStatus::Stopped
        };
        return Ok(ServiceVersionInfo::from_version(service, status)
            .with_latest(Some(version_meta.latest.clone())));
    }

    // Download and extract (will replace existing)
    download::download_service(&app, service.service_type, &service.major, version_meta).await?;

    // Update database
    repository::update_service_minor(&state.db, &id, &version_meta.latest).await?;

    // Restart if was running
    if was_running {
        let updated_service = repository::get_service(&state.db, &id)
            .await?
            .ok_or_else(|| AppError::ServiceNotFound(id.clone()))?;
        manager::start_service(
            &app,
            &state.db,
            &updated_service,
            state.running_services.clone(),
            state.service_logs.clone(),
        )
        .await?;
    }

    let _ = app.emit("service-update-complete", &id);

    info!("[{}] Updated to {}", id, version_meta.latest);

    let updated_service = repository::get_service(&state.db, &id)
        .await?
        .ok_or_else(|| AppError::ServiceNotFound(id.clone()))?;

    let status = if was_running {
        ServiceStatus::Running
    } else {
        ServiceStatus::Stopped
    };

    Ok(ServiceVersionInfo::from_version(updated_service, status)
        .with_latest(Some(version_meta.latest.clone())))
}

/// Removes a service version.
#[tauri::command]
pub async fn remove_service(
    id: String,
    delete_data: bool,
    state: State<'_, AppState>,
) -> Result<()> {
    info!("[{}] Removing (delete_data={})...", id, delete_data);

    // Get service
    let service = repository::get_service(&state.db, &id)
        .await?
        .ok_or_else(|| AppError::ServiceNotFound(id.clone()))?;

    // Stop if running
    if manager::is_service_running(&id, state.running_services.clone()).await {
        manager::stop_service(&id, state.running_services.clone()).await?;
    }

    // Remove binaries
    download::remove_service_binaries(service.service_type, &service.major).await?;

    // Remove data if requested
    if delete_data {
        download::remove_service_data(service.service_type, &service.major).await?;
    }

    // Unregister from database
    repository::unregister_service(&state.db, &id).await?;

    info!("[{}] Removed", id);

    Ok(())
}

// ============================================================================
// START / STOP COMMANDS
// ============================================================================

/// Starts a service.
#[tauri::command]
pub async fn start_service(app: AppHandle, id: String, state: State<'_, AppState>) -> Result<()> {
    require_native_mode(&state.db).await?;

    let service = repository::get_service(&state.db, &id)
        .await?
        .ok_or_else(|| AppError::ServiceNotFound(id.clone()))?;

    manager::start_service(
        &app,
        &state.db,
        &service,
        state.running_services.clone(),
        state.service_logs.clone(),
    )
    .await
}

/// Stops a service.
#[tauri::command]
pub async fn stop_service(id: String, state: State<'_, AppState>) -> Result<()> {
    manager::stop_service(&id, state.running_services.clone()).await
}

/// Restarts a service.
#[tauri::command]
pub async fn restart_service(app: AppHandle, id: String, state: State<'_, AppState>) -> Result<()> {
    require_native_mode(&state.db).await?;

    // Stop if running
    if manager::is_service_running(&id, state.running_services.clone()).await {
        manager::stop_service(&id, state.running_services.clone()).await?;
    }

    // Start
    let service = repository::get_service(&state.db, &id)
        .await?
        .ok_or_else(|| AppError::ServiceNotFound(id.clone()))?;

    manager::start_service(
        &app,
        &state.db,
        &service,
        state.running_services.clone(),
        state.service_logs.clone(),
    )
    .await
}

// ============================================================================
// CONFIGURATION COMMANDS
// ============================================================================

/// Updates service configuration (port, auto_start).
#[tauri::command]
pub async fn update_service_config(
    app: AppHandle,
    id: String,
    port: u16,
    auto_start: bool,
    state: State<'_, AppState>,
) -> Result<()> {
    info!("[{}] Updating config: port={}, auto_start={}", id, port, auto_start);

    // Validate port (only checks internal services, not system ports)
    require_port_assignable(&state.db, port, Some(&id)).await?;

    // Update in database
    repository::update_service_config(&state.db, &id, port, auto_start).await?;

    // Restart if running to apply new port
    if manager::is_service_running(&id, state.running_services.clone()).await {
        manager::stop_service(&id, state.running_services.clone()).await?;

        let service = repository::get_service(&state.db, &id)
            .await?
            .ok_or_else(|| AppError::ServiceNotFound(id.clone()))?;

        manager::start_service(
            &app,
            &state.db,
            &service,
            state.running_services.clone(),
            state.service_logs.clone(),
        )
        .await?;
    }

    Ok(())
}

/// Validates a port for a service.
#[tauri::command]
pub async fn validate_service_port(
    port: u16,
    exclude_service_id: Option<String>,
    state: State<'_, AppState>,
) -> Result<PortValidation> {
    ports::validate_port(&state.db, port, exclude_service_id.as_deref()).await
}

/// Suggests the next available port for a service type.
#[tauri::command]
pub async fn suggest_service_port(
    service_type: String,
    state: State<'_, AppState>,
) -> Result<u16> {
    let service_type = ServiceType::from_str(&service_type)
        .map_err(|e| AppError::InvalidInput(e.to_string()))?;
    ports::suggest_port(&state.db, service_type).await
}

/// Gets logs for a service.
#[tauri::command]
pub async fn get_service_logs(id: String, state: State<'_, AppState>) -> Result<Vec<String>> {
    let logs = state.service_logs.read().map_err(|_| {
        AppError::InvalidInput("Failed to read logs".to_string())
    })?;

    Ok(logs
        .get(&id)
        .map(|v| v.iter().cloned().collect())
        .unwrap_or_default())
}

/// Clears logs for a service.
#[tauri::command]
pub async fn clear_service_logs(id: String, state: State<'_, AppState>) -> Result<()> {
    let mut logs = state.service_logs.write().map_err(|_| {
        AppError::InvalidInput("Failed to write logs".to_string())
    })?;

    if let Some(buffer) = logs.get_mut(&id) {
        buffer.clear();
    }

    Ok(())
}

// ============================================================================
// STARTUP ERROR COMMANDS
// ============================================================================

/// Gets startup errors for datastore services (captured at app launch).
#[tauri::command]
pub async fn get_datastore_startup_errors(
    state: State<'_, AppState>,
) -> Result<std::collections::HashMap<String, serde_json::Value>> {
    Ok(state.datastore_startup_errors.read().await.clone())
}

/// Clears startup error for a specific service.
#[tauri::command]
pub async fn clear_datastore_startup_error(id: String, state: State<'_, AppState>) -> Result<()> {
    state.datastore_startup_errors.write().await.remove(&id);
    Ok(())
}

// ============================================================================
// CREDENTIALS COMMANDS
// ============================================================================

/// Returns default credentials for a service (for .env configuration).
#[tauri::command]
pub async fn get_service_credentials(
    id: String,
    state: State<'_, AppState>,
) -> Result<ServiceCredentials> {
    let service = repository::get_service(&state.db, &id)
        .await?
        .ok_or_else(|| AppError::ServiceNotFound(id.clone()))?;

    Ok(service.service_type.default_credentials(service.port))
}
