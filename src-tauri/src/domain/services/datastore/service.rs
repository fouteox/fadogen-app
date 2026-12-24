//! Datastore service layer, business logic and orchestration.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::str::FromStr;
use std::sync::Arc;

use chrono::NaiveDate;
use log::info;
use sqlx::SqlitePool;
use tokio::sync::RwLock;

use super::model::{
    AvailableServiceVersion, RunningService, ServiceStatus, ServiceType, ServiceVersion,
    ServiceVersionInfo, ServiceVersionMeta, ServicesMetadata, Support,
};
use super::{download, init, manager, ports, repository};
use crate::domain::services::core::ServiceCredentials;
use crate::domain::services::error::{Result, ServiceError};
use crate::infra::cache;
use crate::shared::constants::events;
use crate::shared::event_emitter::EventEmitter;
use crate::shared::events as typed_events;
use crate::shared::events::{
    InstallPhase, emit_install_complete, emit_install_phase, emit_update_complete,
};

/// The user's calendar day, against which an announced end of support is judged.
fn today() -> NaiveDate {
    chrono::Local::now().date_naive()
}

fn emit_status(emitter: &EventEmitter, service_id: &str, status: ServiceStatus) {
    emitter.emit_serialized(
        events::SERVICE_STATUS_CHANGED,
        &typed_events::ServiceStatusChanged {
            service_id: service_id.to_string(),
            status,
        },
    );
}

/// The services an install or an update is changing, by id. The database knows
/// nothing of them until the operation ends, so the lists read them here.
type Operations = Arc<parking_lot::Mutex<HashMap<String, ServiceVersion>>>;

/// An install or an update in progress, over once dropped, however it ends.
/// Its end is told to whoever shows the lists: the one who asked for it may be
/// a project or a switch of mode, which know nothing of them.
struct Operation {
    operations: Operations,
    emitter: EventEmitter,
    id: String,
    outcome: ServiceStatus,
}

impl Operation {
    /// Ends it as a success, which leaves its service in `status`.
    fn succeed(mut self, status: ServiceStatus) {
        self.outcome = status;
    }
}

impl Drop for Operation {
    fn drop(&mut self) {
        self.operations.lock().remove(&self.id);
        emit_status(&self.emitter, &self.id, self.outcome);
    }
}

/// Datastore service holding shared runtime state.
#[derive(Clone)]
pub struct DatastoreService {
    pool: SqlitePool,
    running: Arc<RwLock<HashMap<String, RunningService>>>,
    logs: Arc<parking_lot::RwLock<HashMap<String, VecDeque<String>>>>,
    metadata_cache: Arc<RwLock<Option<ServicesMetadata>>>,
    operations: Operations,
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
            operations: Arc::default(),
        }
    }

    /// Starts the install or the update of `service`, or refuses while another
    /// one works on it: both would write the same archive and the same folder.
    fn begin(&self, emitter: &EventEmitter, service: &ServiceVersion) -> Result<Operation> {
        match self.operations.lock().entry(service.id.clone()) {
            Entry::Occupied(_) => Err(ServiceError::InvalidInput(format!(
                "{} {} is already being installed or updated",
                service.service_type.display_name(),
                service.major
            ))),
            Entry::Vacant(entry) => {
                entry.insert(service.clone());
                Ok(Operation {
                    operations: Arc::clone(&self.operations),
                    emitter: emitter.clone(),
                    id: service.id.clone(),
                    outcome: ServiceStatus::Error,
                })
            }
        }
    }

    /// Returns a reference to the metadata cache for use by commands.
    pub fn metadata_cache(&self) -> &Arc<RwLock<Option<ServicesMetadata>>> {
        &self.metadata_cache
    }

    /// Returns metadata from cache, fetching once if not cached.
    pub async fn require_metadata(&self) -> Result<ServicesMetadata> {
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

    /// Lists all installed services with their runtime status and update info,
    /// and the ones being installed.
    pub async fn list_services(
        &self,
        metadata: Option<&ServicesMetadata>,
    ) -> Result<Vec<ServiceVersionInfo>> {
        // Read ahead of the database: an install that ends in between is
        // then still listed as in progress, rather than nowhere.
        let mut operations = self.operations.lock().clone();
        let mut services = repository::get_all_services(&self.pool).await?;
        let changing: HashSet<_> = operations.keys().cloned().collect();
        for service in &services {
            operations.remove(&service.id);
        }
        services.extend(operations.into_values());
        let running_ids = manager::get_running_service_ids(self.running.clone()).await;
        let today = today();

        let mut result = Vec::with_capacity(services.len());

        for service in services {
            let status = if changing.contains(&service.id) {
                ServiceStatus::Requested
            } else if running_ids.contains(&service.id) {
                ServiceStatus::Running
            } else {
                ServiceStatus::Stopped
            };

            let version_meta = metadata.and_then(|m| {
                m.get(service.service_type.as_str())
                    .and_then(|versions| versions.get(&service.major))
            });

            result.push(ServiceVersionInfo::from_version(
                service,
                status,
                version_meta,
                today,
            ));
        }

        Ok(result)
    }

    /// Gets the service versions offered for installation, merged with
    /// installed status. A major whose support has ended is not offered.
    pub async fn get_available_services(
        &self,
        metadata: &ServicesMetadata,
    ) -> Result<Vec<AvailableServiceVersion>> {
        let installed = repository::get_all_services(&self.pool).await?;
        let mut installed_ids: HashSet<_> = installed.iter().map(|s| s.id.clone()).collect();
        installed_ids.extend(self.operations.lock().keys().cloned());
        Ok(available_services(metadata, &installed_ids, today()))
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
        self.install_service_with(
            emitter,
            (service_type, major),
            port,
            auto_start,
            self.require_metadata(),
            async |version_meta| {
                download::download_and_extract(emitter, service_type, major, version_meta).await?;
                emit_install_phase(emitter, &id, InstallPhase::Initializing);
                init::initialize_data_directory(service_type, major).await
            },
        )
        .await
    }

    async fn install_service_with(
        &self,
        emitter: &EventEmitter,
        (service_type, major): (ServiceType, &str),
        port: u16,
        auto_start: bool,
        metadata: impl Future<Output = Result<ServicesMetadata>>,
        install: impl AsyncFnOnce(&ServiceVersionMeta) -> Result<()>,
    ) -> Result<ServiceVersionInfo> {
        let id = ServiceVersion::make_id(service_type, major);
        info!("[{}] Installing...", id);

        let metadata = metadata.await?;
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

        let mut service = ServiceVersion::new(
            service_type,
            major,
            &version_meta.latest,
            &version_meta.sha256,
            port,
        );
        service.auto_start = auto_start;

        let operation = self.begin(emitter, &service)?;
        if repository::is_service_installed(&self.pool, service_type, major).await? {
            return Err(ServiceError::InvalidInput(format!(
                "{} {} is already installed",
                service_type.display_name(),
                major
            )));
        }

        self.require_port_assignable(port, None).await?;

        emit_install_phase(emitter, &id, InstallPhase::Requested);
        install(version_meta).await?;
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
        // service. The download pipeline cannot emit this, registration and
        // auto-start happen here, after it returns.
        operation.succeed(status);
        emit_install_complete(emitter, &id);

        Ok(ServiceVersionInfo::from_version(
            service,
            status,
            Some(version_meta),
            today(),
        ))
    }

    /// Updates a service to the latest published version and archive.
    pub async fn update_service(
        &self,
        emitter: &EventEmitter,
        id: &str,
    ) -> Result<ServiceVersionInfo> {
        self.update_service_with(
            emitter,
            id,
            self.refresh_metadata(),
            async |service_type, major, metadata| {
                download::download_and_extract(emitter, service_type, major, metadata).await
            },
        )
        .await
    }

    async fn update_service_with(
        &self,
        emitter: &EventEmitter,
        id: &str,
        metadata: impl Future<Output = Result<ServicesMetadata>>,
        install: impl AsyncFnOnce(ServiceType, &str, &ServiceVersionMeta) -> Result<()>,
    ) -> Result<ServiceVersionInfo> {
        info!("[{}] Updating...", id);

        let service = self.get_service(id).await?;

        let metadata = metadata.await?;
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

        let was_running = manager::is_service_running(id, self.running.clone()).await;
        let original_status = if was_running {
            ServiceStatus::Running
        } else {
            ServiceStatus::Stopped
        };

        if !service.has_update(version_meta) {
            info!("[{}] Already up to date", id);
            emit_status(emitter, id, original_status);
            return Ok(ServiceVersionInfo::from_version(
                service,
                original_status,
                Some(version_meta),
                today(),
            ));
        }

        let operation = self.begin(emitter, &service)?;
        emit_install_phase(emitter, id, InstallPhase::Requested);

        if was_running {
            manager::stop_service(id, self.running.clone()).await?;
        }

        install(service.service_type, &service.major, version_meta).await?;

        repository::update_service_package(
            &self.pool,
            id,
            &version_meta.latest,
            &version_meta.sha256,
        )
        .await?;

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

        operation.succeed(original_status);
        emit_update_complete(emitter, id);
        info!("[{}] Updated to {}", id, version_meta.latest);

        Ok(ServiceVersionInfo::from_version(
            updated,
            original_status,
            Some(version_meta),
            today(),
        ))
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

        // The service is gone, drop its log buffer so it does not leak across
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

    /// Starts a service.
    pub async fn start_service(&self, emitter: &EventEmitter, id: &str) -> Result<()> {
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

    /// Starts a service unless Fadogen already runs it. One that cannot
    /// start says why: its port may be held by a server that is not ours,
    /// and whoever is about to write to it must not take that one for it.
    pub async fn ensure_running(&self, emitter: &EventEmitter, id: &str) -> Result<()> {
        if manager::is_service_running(id, self.running.clone()).await {
            return Ok(());
        }
        match self.start_service(emitter, id).await {
            Ok(()) => {
                emit_status(emitter, id, ServiceStatus::Running);
                Ok(())
            }
            Err(ServiceError::AlreadyRunning(_)) => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// The ids of the services Fadogen runs.
    pub async fn running_ids(&self) -> Vec<String> {
        manager::get_running_service_ids(self.running.clone()).await
    }

    /// Stops a service.
    pub async fn stop_service(&self, id: &str) -> Result<()> {
        manager::stop_service(id, self.running.clone()).await
    }

    /// Gets credentials for a service.
    pub async fn get_credentials(&self, id: &str) -> Result<ServiceCredentials> {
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

/// The versions `metadata` offers for installation on `today`, sorted: only
/// supported majors. A deprecated or ended major stays installable by name,
/// for a project whose data needs it, but is never offered: neither the add
/// dialog nor a new project's prerequisites pick it.
fn available_services(
    metadata: &ServicesMetadata,
    installed_ids: &HashSet<String>,
    today: NaiveDate,
) -> Vec<AvailableServiceVersion> {
    let mut result = Vec::new();
    for (type_str, versions) in metadata {
        let Ok(service_type) = ServiceType::from_str(type_str) else {
            continue;
        };
        for (major, meta) in versions {
            if meta.support(today) != Support::Supported {
                continue;
            }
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
    sort_available_services(&mut result);
    result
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

    const INSTALLED_SHA256: &str =
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const REPACKAGED_SHA256: &str =
        "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    async fn installed_service(
        pool: SqlitePool,
    ) -> (DatastoreService, ServiceVersion, EventEmitter) {
        let major = format!("package-test-{}", uuid::Uuid::new_v4());
        let installed =
            ServiceVersion::new(ServiceType::Redis, major, "8.0.3", INSTALLED_SHA256, 0);
        repository::register_service(&pool, &installed)
            .await
            .unwrap();
        let service = DatastoreService::new(pool, Arc::default(), Arc::default());
        let emitter: EventEmitter = Arc::new(|_: &str, _: serde_json::Value| {});
        (service, installed, emitter)
    }

    fn metadata(installed: &ServiceVersion, latest: &str, sha256: &str) -> ServicesMetadata {
        HashMap::from([(
            installed.service_type.as_str().into(),
            HashMap::from([(
                installed.major.clone(),
                ServiceVersionMeta {
                    latest: latest.into(),
                    sha256: sha256.into(),
                    filename: "redis-test.tar.gz".into(),
                    deprecation_date: None,
                    disable_date: None,
                },
            )]),
        )])
    }

    #[sqlx::test]
    async fn listing_detects_a_repackaged_installed_version(pool: SqlitePool) {
        let (service, installed, _) = installed_service(pool).await;
        let metadata = metadata(&installed, &installed.minor, REPACKAGED_SHA256);

        let listed = service.list_services(Some(&metadata)).await.unwrap();

        assert!(listed[0].update_available);
        assert_eq!(listed[0].latest_minor.as_deref(), Some("8.0.3"));
    }

    #[sqlx::test]
    async fn listing_does_not_offer_the_installed_archive_again(pool: SqlitePool) {
        let (service, installed, _) = installed_service(pool).await;
        let metadata = metadata(&installed, &installed.minor, INSTALLED_SHA256);

        let listed = service.list_services(Some(&metadata)).await.unwrap();

        assert!(!listed[0].update_available);
        assert_eq!(listed[0].latest_minor.as_deref(), Some("8.0.3"));
    }

    /// What the lists and a second install say of an install, from its start
    /// to its end.
    #[sqlx::test]
    async fn an_install_in_progress_is_listed_and_refuses_another_one(pool: SqlitePool) {
        let (service, neighbour, _) = installed_service(pool).await;
        // Each change of status, and whether its service was still being
        // installed when it was told.
        let told = Arc::new(parking_lot::Mutex::new(Vec::new()));
        let emitter: EventEmitter = {
            let (told, operations) = (Arc::clone(&told), Arc::clone(&service.operations));
            Arc::new(move |event: &str, payload: serde_json::Value| {
                if event == events::SERVICE_STATUS_CHANGED {
                    let id = payload["serviceId"].as_str().unwrap().to_string();
                    let installing = operations.lock().contains_key(&id);
                    told.lock().push((id, installing));
                }
            })
        };
        let major = format!("install-test-{}", uuid::Uuid::new_v4());
        let wanted = ServiceVersion::new(ServiceType::Redis, &major, "8.0.3", INSTALLED_SHA256, 1);
        let published = metadata(&wanted, "8.0.3", INSTALLED_SHA256);
        let install = async |work: Result<()>| {
            let ran = std::cell::Cell::new(false);
            let outcome = service
                .install_service_with(
                    &emitter,
                    (ServiceType::Redis, &major),
                    1,
                    false,
                    async { Ok(published.clone()) },
                    async |_| {
                        ran.set(true);
                        work
                    },
                )
                .await;
            (ran.get(), outcome)
        };
        let status = async |id: &str| {
            let listed = service.list_services(Some(&published)).await.unwrap();
            let rows: Vec<_> = listed.iter().filter(|row| row.id == id).collect();
            assert!(rows.len() < 2, "listed twice");
            rows.first().map(|row| (row.minor.clone(), row.status))
        };

        let failed = service
            .install_service_with(
                &emitter,
                (ServiceType::Redis, &major),
                1,
                false,
                async { Ok(published.clone()) },
                async |_| {
                    assert_eq!(
                        status(&wanted.id).await,
                        Some(("8.0.3".into(), ServiceStatus::Requested))
                    );
                    assert_eq!(
                        status(&neighbour.id).await.map(|(_, status)| status),
                        Some(ServiceStatus::Stopped)
                    );
                    let offered = service.get_available_services(&published).await.unwrap();
                    assert!(offered.iter().all(|offer| offer.is_installed));
                    let (ran, second) = install(Ok(())).await;
                    assert!(!ran, "the second install wrote over the first one");
                    assert!(second.unwrap_err().to_string().contains("already being"));
                    Err(ServiceError::InvalidInput("no network".into()))
                },
            )
            .await;
        assert!(failed.unwrap_err().to_string().contains("no network"));
        assert_eq!(
            *told.lock(),
            [(wanted.id.clone(), false)],
            "the lists are read again once the failed install has left them"
        );
        assert_eq!(
            status(&wanted.id).await,
            None,
            "a failed install stays listed"
        );

        let (ran, installed) = install(Ok(())).await;
        assert!(ran, "a failed install blocks the next one");
        installed.unwrap();
        assert_eq!(
            status(&wanted.id).await,
            Some(("8.0.3".into(), ServiceStatus::Stopped))
        );
    }

    fn day(year: i32, month: u32, date: u32) -> Option<NaiveDate> {
        NaiveDate::from_ymd_opt(year, month, date)
    }

    fn date_every_major(
        metadata: &mut ServicesMetadata,
        deprecated: Option<NaiveDate>,
        disabled: Option<NaiveDate>,
    ) {
        for versions in metadata.values_mut() {
            for meta in versions.values_mut() {
                meta.deprecation_date = deprecated;
                meta.disable_date = disabled;
            }
        }
    }

    #[sqlx::test]
    async fn listing_marks_an_installed_major_homebrew_disabled(pool: SqlitePool) {
        let (service, installed, _) = installed_service(pool).await;
        let mut metadata = metadata(&installed, &installed.minor, INSTALLED_SHA256);
        date_every_major(&mut metadata, day(1999, 1, 1), day(2000, 1, 1));

        let listed = service.list_services(Some(&metadata)).await.unwrap();

        assert_eq!(
            listed[0].support,
            Support::Ended {
                since: day(2000, 1, 1).unwrap()
            }
        );
        assert!(!listed[0].update_available);
    }

    #[sqlx::test]
    async fn listing_marks_an_installed_major_homebrew_deprecated(pool: SqlitePool) {
        let (service, installed, _) = installed_service(pool).await;
        let mut metadata = metadata(&installed, &installed.minor, INSTALLED_SHA256);
        date_every_major(&mut metadata, day(2000, 1, 1), day(2999, 1, 1));

        let listed = service.list_services(Some(&metadata)).await.unwrap();

        assert_eq!(
            listed[0].support,
            Support::Deprecated {
                updates_end_on: day(2999, 1, 1)
            }
        );
    }

    #[sqlx::test]
    async fn listing_keeps_a_major_supported_until_its_announced_deprecation(pool: SqlitePool) {
        let (service, installed, _) = installed_service(pool).await;
        let mut metadata = metadata(&installed, &installed.minor, INSTALLED_SHA256);
        date_every_major(&mut metadata, day(2998, 1, 1), day(2999, 1, 1));

        let listed = service.list_services(Some(&metadata)).await.unwrap();

        assert_eq!(listed[0].support, Support::Supported);
    }

    fn dated(
        service: &str,
        majors: &[(&str, Option<NaiveDate>, Option<NaiveDate>)],
    ) -> ServicesMetadata {
        HashMap::from([(
            service.to_string(),
            majors
                .iter()
                .map(|(major, deprecated, disabled)| {
                    (
                        (*major).to_string(),
                        ServiceVersionMeta {
                            latest: format!("{major}.1"),
                            sha256: INSTALLED_SHA256.into(),
                            filename: format!("{service}-{major}.tar.gz"),
                            deprecation_date: *deprecated,
                            disable_date: *disabled,
                        },
                    )
                })
                .collect(),
        )])
    }

    #[test]
    fn only_a_supported_major_is_offered_for_installation() {
        // PostgreSQL as Homebrew dates it on 2026-12-06: 14 disabled, 15
        // deprecated in a year, 16 deprecated today, 18 undated.
        let metadata = dated(
            "postgresql",
            &[
                ("14", day(2025, 11, 12), day(2026, 11, 30)),
                ("15", day(2027, 11, 11), day(2028, 11, 11)),
                ("16", day(2026, 12, 6), day(2027, 12, 6)),
                ("18", None, None),
            ],
        );
        let today = day(2026, 12, 6).unwrap();

        let offered = available_services(&metadata, &HashSet::new(), today);

        let majors: Vec<&str> = offered.iter().map(|s| s.major.as_str()).collect();
        assert_eq!(majors, vec!["15", "18"]);
    }

    #[test]
    fn the_latest_offered_major_skips_a_deprecated_one() {
        // A new project's prerequisites install the highest offered major:
        // a newer major deprecated before an older one never becomes that pick.
        let metadata = dated("redis", &[("8", None, None), ("9", day(2026, 1, 1), None)]);
        let today = day(2026, 12, 6).unwrap();

        let installed = HashSet::from([ServiceVersion::make_id(ServiceType::Redis, "8")]);
        let offered = available_services(&metadata, &installed, today);

        assert_eq!(offered.len(), 1);
        assert!(offered[0].is_installed);
    }

    #[sqlx::test]
    async fn listing_detects_a_newer_version(pool: SqlitePool) {
        let (service, installed, _) = installed_service(pool).await;
        let metadata = metadata(&installed, "8.0.4", INSTALLED_SHA256);

        let listed = service.list_services(Some(&metadata)).await.unwrap();

        assert!(listed[0].update_available);
        assert_eq!(listed[0].latest_minor.as_deref(), Some("8.0.4"));
    }

    #[sqlx::test]
    async fn listing_without_matching_metadata_has_no_update(pool: SqlitePool) {
        let (service, _, _) = installed_service(pool).await;
        let empty = HashMap::new();

        for metadata in [None, Some(&empty)] {
            let listed = service.list_services(metadata).await.unwrap();
            assert!(!listed[0].update_available);
            assert_eq!(listed[0].latest_minor, None);
        }
    }

    #[sqlx::test]
    async fn registration_persists_the_archive_digest_for_every_service_reader(pool: SqlitePool) {
        let (service, installed, _) = installed_service(pool).await;
        let single = repository::get_service(&service.pool, &installed.id)
            .await
            .unwrap()
            .unwrap();
        let all = repository::get_all_services(&service.pool).await.unwrap();
        let auto_start = repository::get_auto_start_services(&service.pool)
            .await
            .unwrap();

        for read in [single, all[0].clone(), auto_start[0].clone()] {
            assert_eq!(
                serde_json::to_value(read).unwrap(),
                serde_json::to_value(&installed).unwrap()
            );
        }
    }

    #[sqlx::test]
    async fn update_installs_a_repackaged_version_and_persists_its_digest(pool: SqlitePool) {
        let (service, installed, emitter) = installed_service(pool).await;
        let metadata = metadata(&installed, &installed.minor, REPACKAGED_SHA256);
        let mut downloaded = false;

        let updated = service
            .update_service_with(
                &emitter,
                &installed.id,
                async { Ok(metadata) },
                async |_, _, metadata| {
                    assert_eq!(metadata.sha256, REPACKAGED_SHA256);
                    let before = service.get_service(&installed.id).await.unwrap();
                    assert_eq!(before.archive_sha256, INSTALLED_SHA256);
                    let listed = service.list_services(None).await.unwrap();
                    assert_eq!(listed[0].status, ServiceStatus::Requested);
                    downloaded = true;
                    Ok(())
                },
            )
            .await
            .unwrap();

        assert!(downloaded);
        assert_eq!(updated.minor, installed.minor);
        assert!(!updated.update_available);
        let persisted = service.get_service(&installed.id).await.unwrap();
        let mut expected = installed;
        expected.archive_sha256 = REPACKAGED_SHA256.into();
        assert_eq!(
            serde_json::to_value(persisted).unwrap(),
            serde_json::to_value(expected).unwrap()
        );
    }

    #[sqlx::test]
    async fn update_persists_the_newer_version_and_its_digest(pool: SqlitePool) {
        let (service, installed, emitter) = installed_service(pool).await;
        let metadata = metadata(&installed, "8.0.4", REPACKAGED_SHA256);

        let updated = service
            .update_service_with(
                &emitter,
                &installed.id,
                async { Ok(metadata) },
                async |_, _, _| Ok(()),
            )
            .await
            .unwrap();

        assert_eq!(updated.minor, "8.0.4");
        assert!(!updated.update_available);
        let persisted = service.get_service(&installed.id).await.unwrap();
        assert_eq!(persisted.minor, "8.0.4");
        assert_eq!(persisted.archive_sha256, REPACKAGED_SHA256);
    }

    #[sqlx::test]
    async fn failed_installation_preserves_the_recorded_version_and_digest(pool: SqlitePool) {
        let (service, installed, emitter) = installed_service(pool).await;
        let metadata = metadata(&installed, "8.0.4", REPACKAGED_SHA256);

        let result = service
            .update_service_with(
                &emitter,
                &installed.id,
                async { Ok(metadata) },
                async |_, _, _| Err(ServiceError::InitFailed("extraction failed".into())),
            )
            .await;

        assert!(matches!(result, Err(ServiceError::InitFailed(_))));
        let persisted = service.get_service(&installed.id).await.unwrap();
        assert_eq!(
            serde_json::to_value(persisted).unwrap(),
            serde_json::to_value(installed).unwrap()
        );
    }

    #[cfg(unix)]
    async fn track_test_process(service: &DatastoreService, installed: &ServiceVersion) -> u32 {
        let child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let pid = child.id();
        service.running.write().await.insert(
            installed.id.clone(),
            RunningService {
                child,
                pid,
                service_type: installed.service_type,
                major: installed.major.clone(),
                port: installed.port,
            },
        );
        pid
    }

    #[cfg(unix)]
    async fn reap_test_process(service: &DatastoreService, id: &str, pid: u32) -> bool {
        let Some(mut running) = service.running.write().await.remove(id) else {
            return false;
        };
        let still_running = running.pid == pid && running.child.try_wait().unwrap().is_none();
        let _ = running.child.kill();
        running.child.wait().unwrap();
        still_running
    }

    #[cfg(unix)]
    #[sqlx::test]
    async fn identical_archive_does_not_stop_the_running_service(pool: SqlitePool) {
        let (service, installed, emitter) = installed_service(pool).await;
        let metadata = metadata(&installed, &installed.minor, INSTALLED_SHA256);
        let pid = track_test_process(&service, &installed).await;

        let result = service
            .update_service_with(
                &emitter,
                &installed.id,
                async { Ok(metadata) },
                async |_, _, _| panic!("the installed archive must not be downloaded"),
            )
            .await;
        let still_running = reap_test_process(&service, &installed.id, pid).await;

        assert!(
            still_running,
            "the same child must remain alive and tracked"
        );
        let updated = result.unwrap();
        assert_eq!(updated.status, ServiceStatus::Running);
        assert!(!updated.update_available);
    }

    #[cfg(unix)]
    #[sqlx::test]
    async fn metadata_failure_does_not_stop_the_running_service(pool: SqlitePool) {
        let (service, installed, emitter) = installed_service(pool).await;

        for metadata in [
            Err(ServiceError::MetadataUnavailable("Services".into())),
            Ok(HashMap::new()),
        ] {
            let pid = track_test_process(&service, &installed).await;
            let result = service
                .update_service_with(
                    &emitter,
                    &installed.id,
                    async { metadata },
                    async |_, _, _| panic!("missing metadata must not start an installation"),
                )
                .await;
            let still_running = reap_test_process(&service, &installed.id, pid).await;

            assert!(result.is_err());
            assert!(
                still_running,
                "the same child must remain alive and tracked"
            );
        }
    }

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

    #[sqlx::test]
    async fn no_datastore_gesture_is_refused_for_a_mode(pool: SqlitePool) {
        let (service, installed, emitter) = installed_service(pool).await;

        // Every gesture runs its own checks and no mode's: a database and a
        // cache are pilotable whatever the projects run in (ADR 0025).
        for (gesture, failure) in [
            ("start", service.start_service(&emitter, "absent").await),
            (
                "update",
                service.update_service(&emitter, "absent").await.map(|_| ()),
            ),
        ] {
            assert!(
                matches!(failure, Err(ServiceError::NotFound(_))),
                "{gesture} must reach the missing row, not a mode refusal: {failure:?}"
            );
        }

        *service.metadata_cache.write().await =
            Some(metadata(&installed, "8.0.3", INSTALLED_SHA256));
        let duplicate = service
            .install_service(
                &emitter,
                installed.service_type,
                &installed.major,
                6379,
                false,
            )
            .await;
        assert!(
            matches!(&duplicate, Err(ServiceError::InvalidInput(why)) if why.contains("already installed")),
            "install must reach the duplicate check, not a mode refusal: {duplicate:?}"
        );
    }
}
