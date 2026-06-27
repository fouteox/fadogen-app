//! Datastore service layer — business logic and orchestration.

use std::collections::{HashMap, HashSet, VecDeque};
use std::str::FromStr;
use std::sync::Arc;

use log::info;
use sqlx::SqlitePool;
use tokio::sync::RwLock;

use super::model::{
    AvailableServiceVersion, RunningService, ServiceStatus, ServiceType, ServiceVersion,
    ServiceVersionInfo, ServicesMetadata,
};
use super::{download, init, manager, ports, repository};
use crate::domain::services::error::{Result, ServiceError};
use crate::domain::settings::DevMode;
use crate::domain::settings::repository::get_dev_mode;
use crate::infra::cache;
use crate::shared::constants::events;
use crate::shared::event_emitter::EventEmitter;
use crate::shared::events as typed_events;
use crate::shared::events::{
    InstallPhase, emit_install_complete, emit_install_phase, emit_update_complete,
};

fn emit_status(emitter: &EventEmitter, service_id: &str, status: ServiceStatus) {
    emitter.emit_serialized(
        events::SERVICE_STATUS_CHANGED,
        &typed_events::ServiceStatusChanged {
            service_id: service_id.to_string(),
            status,
        },
    );
}

/// Datastore service holding shared runtime state.
#[derive(Clone)]
pub struct DatastoreService {
    pool: SqlitePool,
    running: Arc<RwLock<HashMap<String, RunningService>>>,
    logs: Arc<parking_lot::RwLock<HashMap<String, VecDeque<String>>>>,
    metadata_cache: Arc<RwLock<Option<ServicesMetadata>>>,
}

impl DatastoreService {
    pub fn new(
        pool: SqlitePool,
        running: Arc<RwLock<HashMap<String, RunningService>>>,
        logs: Arc<parking_lot::RwLock<HashMap<String, VecDeque<String>>>>,
    ) -> Self {
        Self {
            pool,
            running,
            logs,
            metadata_cache: Arc::new(RwLock::new(None)),
        }
    }

    /// Returns a reference to the metadata cache for use by commands.
    pub fn metadata_cache(&self) -> &Arc<RwLock<Option<ServicesMetadata>>> {
        &self.metadata_cache
    }

    /// Returns metadata from cache, fetching once if not cached.
    async fn require_metadata(&self) -> Result<ServicesMetadata> {
        cache::get_or_fetch_once(&self.metadata_cache, download::fetch_metadata, "Services")
            .await
            .ok_or_else(|| ServiceError::MetadataUnavailable("Services".into()))
    }

    /// Returns metadata, always force-refreshing from the network.
    pub async fn refresh_metadata(&self) -> Result<ServicesMetadata> {
        cache::get_or_fetch(
            &self.metadata_cache,
            true,
            download::fetch_metadata,
            "Services",
        )
        .await
        .ok_or_else(|| ServiceError::MetadataUnavailable("Services".into()))
    }

    /// Validates that Docker mode is not active.
    pub async fn require_native_mode(&self) -> Result<()> {
        let mode = get_dev_mode(&self.pool).await?;
        if mode == DevMode::Docker {
            return Err(ServiceError::InitFailed(
                "Databases and caches are not available in Docker mode. Each project manages its own services via docker-compose.".to_string(),
            ));
        }
        Ok(())
    }

    /// Fetches a service by ID, returning an error if not found.
    async fn get_service(&self, id: &str) -> Result<ServiceVersion> {
        repository::get_service(&self.pool, id)
            .await?
            .ok_or_else(|| ServiceError::NotFound(id.to_string()))
    }

    /// Validates that a port can be assigned (not used by another internal service).
    async fn require_port_assignable(
        &self,
        port: u16,
        exclude_service_id: Option<&str>,
    ) -> Result<()> {
        let exclude = exclude_service_id.unwrap_or("");
        if let Some(conflict_id) = ports::find_port_conflict(&self.pool, port, exclude).await? {
            return Err(ServiceError::PortInUse {
                port,
                process_info: format!("service {}", conflict_id),
            });
        }
        Ok(())
    }

    /// Lists all installed services with their runtime status and update info.
    pub async fn list_services(
        &self,
        metadata: Option<&ServicesMetadata>,
    ) -> Result<Vec<ServiceVersionInfo>> {
        let services = repository::get_all_services(&self.pool).await?;
        let running_ids = manager::get_running_service_ids(self.running.clone()).await;

        let mut result = Vec::with_capacity(services.len());

        for service in services {
            let status = if running_ids.contains(&service.id) {
                ServiceStatus::Running
            } else {
                ServiceStatus::Stopped
            };

            let latest = metadata.and_then(|m| {
                m.get(service.service_type.as_str())
                    .and_then(|versions| versions.get(&service.major))
                    .map(|meta| meta.latest.clone())
            });

            result.push(ServiceVersionInfo::from_version(service, status).with_latest(latest));
        }

        Ok(result)
    }

    /// Gets available service versions from metadata, merged with installed status.
    pub async fn get_available_services(
        &self,
        metadata: &ServicesMetadata,
    ) -> Result<Vec<AvailableServiceVersion>> {
        let installed = repository::get_all_services(&self.pool).await?;
        let installed_ids: HashSet<_> = installed.iter().map(|s| s.id.clone()).collect();

        let mut result = Vec::new();

        for (type_str, versions) in metadata {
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

        sort_available_services(&mut result);

        Ok(result)
    }

    /// Installs a service: validate, download, init, register, optionally auto-start.
    pub async fn install_service(
        &self,
        emitter: &EventEmitter,
        service_type: ServiceType,
        major: &str,
        port: u16,
        auto_start: bool,
    ) -> Result<ServiceVersionInfo> {
        let id = ServiceVersion::make_id(service_type, major);
        info!("[{}] Installing...", id);

        emit_install_phase(emitter, &id, InstallPhase::Requested);

        self.require_native_mode().await?;

        if repository::is_service_installed(&self.pool, service_type, major).await? {
            return Err(ServiceError::InvalidInput(format!(
                "{} {} is already installed",
                service_type.display_name(),
                major
            )));
        }

        self.require_port_assignable(port, None).await?;

        let metadata = self.require_metadata().await?;
        let version_meta = metadata
            .get(service_type.as_str())
            .and_then(|versions| versions.get(major))
            .ok_or_else(|| {
                ServiceError::InvalidInput(format!(
                    "{} {} not found in available versions",
                    service_type.display_name(),
                    major
                ))
            })?;

        download::download_and_extract(emitter, service_type, major, version_meta).await?;

        emit_install_phase(emitter, &id, InstallPhase::Initializing);
        init::initialize_data_directory(service_type, major).await?;

        let mut service = ServiceVersion::new(service_type, major, &version_meta.latest, port);
        service.auto_start = auto_start;
        repository::register_service(&self.pool, &service).await?;

        info!("[{}] Installed successfully", id);

        let status = if auto_start {
            let started = crate::domain::services::core::auto_start::try_auto_start(&id, || {
                manager::start_service(
                    emitter,
                    &self.pool,
                    &service,
                    self.running.clone(),
                    self.logs.clone(),
                )
            })
            .await;
            if started {
                ServiceStatus::Running
            } else {
                ServiceStatus::Stopped
            }
        } else {
            ServiceStatus::Stopped
        };

        // Signal completion only now: the row is registered and the final
        // running state is settled, so the frontend refetch reads a consistent
        // service. The download pipeline cannot emit this — registration and
        // auto-start happen here, after it returns.
        emit_install_complete(emitter, &id);

        Ok(ServiceVersionInfo::from_version(service, status))
    }

    /// Updates a service to the latest patch version.
    pub async fn update_service(
        &self,
        emitter: &EventEmitter,
        id: &str,
    ) -> Result<ServiceVersionInfo> {
        info!("[{}] Updating...", id);

        self.require_native_mode().await?;

        let service = self.get_service(id).await?;

        let was_running = manager::is_service_running(id, self.running.clone()).await;
        let original_status = if was_running {
            ServiceStatus::Running
        } else {
            ServiceStatus::Stopped
        };

        emit_install_phase(emitter, id, InstallPhase::Requested);

        if was_running {
            manager::stop_service(id, self.running.clone()).await?;
        }

        let metadata = self.refresh_metadata().await?;
        let version_meta = metadata
            .get(service.service_type.as_str())
            .and_then(|versions| versions.get(&service.major))
            .ok_or_else(|| {
                ServiceError::InvalidInput(format!(
                    "{} {} not found in available versions",
                    service.service_type.display_name(),
                    service.major
                ))
            })?;

        if version_meta.latest == service.minor {
            info!("[{}] Already up to date", id);
            emit_status(emitter, id, original_status);
            return Ok(ServiceVersionInfo::from_version(service, original_status)
                .with_latest(Some(version_meta.latest.clone())));
        }

        download::download_and_extract(emitter, service.service_type, &service.major, version_meta)
            .await?;

        repository::update_service_minor(&self.pool, id, &version_meta.latest).await?;

        let updated = self.get_service(id).await?;

        if was_running {
            manager::start_service(
                emitter,
                &self.pool,
                &updated,
                self.running.clone(),
                self.logs.clone(),
            )
            .await?;
        }

        emit_update_complete(emitter, id);
        info!("[{}] Updated to {}", id, version_meta.latest);

        Ok(ServiceVersionInfo::from_version(updated, original_status)
            .with_latest(Some(version_meta.latest.clone())))
    }

    /// Removes a service: stop, remove binaries/data, unregister.
    pub async fn remove_service(&self, id: &str, delete_data: bool) -> Result<()> {
        info!("[{}] Removing (delete_data={})...", id, delete_data);

        let service = self.get_service(id).await?;

        if manager::is_service_running(id, self.running.clone()).await {
            manager::stop_service(id, self.running.clone()).await?;
        }

        download::remove_service_binaries(service.service_type, &service.major).await?;

        if delete_data {
            download::remove_service_data(service.service_type, &service.major).await?;
        }

        repository::unregister_service(&self.pool, id).await?;

        // The service is gone — drop its log buffer so it does not leak across
        // install/remove cycles.
        self.logs.write().remove(id);

        info!("[{}] Removed", id);

        Ok(())
    }

    /// Updates service config and restarts if running.
    pub async fn update_config(
        &self,
        emitter: &EventEmitter,
        id: &str,
        port: u16,
        auto_start: bool,
    ) -> Result<()> {
        info!(
            "[{}] Updating config: port={}, auto_start={}",
            id, port, auto_start
        );

        self.require_port_assignable(port, Some(id)).await?;
        repository::update_service_config(&self.pool, id, port, auto_start).await?;

        if manager::is_service_running(id, self.running.clone()).await {
            manager::stop_service(id, self.running.clone()).await?;

            let service = self.get_service(id).await?;

            manager::start_service(
                emitter,
                &self.pool,
                &service,
                self.running.clone(),
                self.logs.clone(),
            )
            .await?;
        }

        Ok(())
    }

    /// Starts a service after mode validation.
    pub async fn start_service(&self, emitter: &EventEmitter, id: &str) -> Result<()> {
        self.require_native_mode().await?;

        let svc = self.get_service(id).await?;

        manager::start_service(
            emitter,
            &self.pool,
            &svc,
            self.running.clone(),
            self.logs.clone(),
        )
        .await
    }

    /// Stops a service.
    pub async fn stop_service(&self, id: &str) -> Result<()> {
        manager::stop_service(id, self.running.clone()).await
    }

    /// Restarts a service (stop if running, then start).
    pub async fn restart_service(&self, emitter: &EventEmitter, id: &str) -> Result<()> {
        self.require_native_mode().await?;

        if manager::is_service_running(id, self.running.clone()).await {
            manager::stop_service(id, self.running.clone()).await?;
        }

        let svc = self.get_service(id).await?;

        manager::start_service(
            emitter,
            &self.pool,
            &svc,
            self.running.clone(),
            self.logs.clone(),
        )
        .await
    }

    /// Gets credentials for a service.
    pub async fn get_credentials(&self, id: &str) -> Result<super::model::ServiceCredentials> {
        let svc = self.get_service(id).await?;

        Ok(svc.service_type.default_credentials(svc.port))
    }

    /// Gets logs for a service.
    pub fn get_logs(&self, id: &str) -> Vec<String> {
        self.logs
            .read()
            .get(id)
            .map(|v| v.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// Clears logs for a service.
    pub fn clear_logs(&self, id: &str) {
        if let Some(buffer) = self.logs.write().get_mut(id) {
            buffer.clear();
        }
    }
}

/// Sorts available services by type name, then by major version numerically.
fn sort_available_services(services: &mut [AvailableServiceVersion]) {
    services.sort_by(|a, b| {
        a.service_type
            .as_str()
            .cmp(b.service_type.as_str())
            .then_with(|| {
                let a_num = a.major.parse::<u32>().unwrap_or(u32::MAX);
                let b_num = b.major.parse::<u32>().unwrap_or(u32::MAX);
                a_num.cmp(&b_num)
            })
    });
}

#[cfg(test)]
mod tests {
    use super::super::model::{AvailableServiceVersion, ServiceType};
    use super::*;

    fn make_available(service_type: ServiceType, major: &str) -> AvailableServiceVersion {
        AvailableServiceVersion {
            service_type,
            category: service_type.category(),
            display_name: service_type.display_name().to_string(),
            major: major.to_string(),
            latest: format!("{}.0.0", major),
            is_installed: false,
        }
    }

    #[test]
    fn sort_available_services_numeric_order() {
        let mut services = vec![
            make_available(ServiceType::MariaDB, "10"),
            make_available(ServiceType::MariaDB, "8"),
            make_available(ServiceType::MariaDB, "12"),
            make_available(ServiceType::MariaDB, "11"),
            make_available(ServiceType::MariaDB, "9"),
        ];

        sort_available_services(&mut services);

        let majors: Vec<&str> = services.iter().map(|s| s.major.as_str()).collect();
        assert_eq!(majors, vec!["8", "9", "10", "11", "12"]);
    }

    #[test]
    fn sort_available_services_groups_by_type_then_numeric() {
        let mut services = vec![
            make_available(ServiceType::Redis, "7"),
            make_available(ServiceType::MariaDB, "11"),
            make_available(ServiceType::Redis, "6"),
            make_available(ServiceType::MariaDB, "10"),
        ];

        sort_available_services(&mut services);

        let result: Vec<(&str, &str)> = services
            .iter()
            .map(|s| (s.service_type.as_str(), s.major.as_str()))
            .collect();
        assert_eq!(
            result,
            vec![
                ("mariadb", "10"),
                ("mariadb", "11"),
                ("redis", "6"),
                ("redis", "7"),
            ]
        );
    }
}
