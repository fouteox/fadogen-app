use std::collections::HashSet;

use crate::domain::projects::DevMode;

use crate::domain::services::datastore::model::{
    AvailableServiceVersion, ServiceType, ServiceVersion,
};
use crate::domain::services::mode::native_plan::NativeBuilds;
use crate::domain::services::singleton::{ProjectSingleton, ServiceRunStatus};
use crate::domain::units::catalog::CacheEngine;

use super::model::{
    CreateLaravelProjectRequest, CreateSymfonyProjectRequest, Database, DatastoreAction,
    OutdatedDatastoreChoices, QueueBackend, QueueService,
};

/// Determines which datastore service types are required by the project request.
pub fn required_datastore_types(request: &CreateLaravelProjectRequest) -> Vec<ServiceType> {
    let mut types = Vec::new();
    match request.database {
        Database::Sqlite => {}
        Database::Mysql => types.push(ServiceType::MySQL),
        Database::Mariadb => types.push(ServiceType::MariaDB),
        Database::Postgresql => types.push(ServiceType::PostgreSQL),
    }
    types.extend(request.cache_service());
    types
}

/// Determines which singleton services are required by the project request.
pub fn required_singletons(request: &CreateLaravelProjectRequest) -> Vec<ProjectSingleton> {
    let mut singletons = Vec::new();
    if request.reverb {
        singletons.push(ProjectSingleton::Reverb);
    }
    if request.scout {
        singletons.push(ProjectSingleton::Typesense);
    }
    if request.s3_storage {
        singletons.push(ProjectSingleton::Garage);
    }
    singletons
}

/// Framework-neutral input of [build_pre_pipeline_plan]: which services the
/// request needs, and the user's choices for the outdated ones.
pub struct ServiceRequirements {
    pub datastores: Vec<ServiceType>,
    pub singletons: Vec<ProjectSingleton>,
    pub outdated_choices: OutdatedDatastoreChoices,
    /// The mode the request creates its project in.
    pub mode: DevMode,
}

impl ServiceRequirements {
    /// The requirements as a creation in `mode` provisions them. A
    /// Container-mode pod carries every datastore itself (ADR 0016), while
    /// the shared services stay native in either mode and a pod reaches them
    /// on the host gateway (ADR 0025), so those are installed and started
    /// exactly like a native creation does, or the project's `.env` would
    /// name a server the machine does not run (issue #138).
    fn for_mode(mut self, mode: DevMode) -> Self {
        if mode == DevMode::Container {
            self.datastores.clear();
        }
        self
    }

    /// Drops the shared services the pod of a Container-mode creation will
    /// carry itself, those `builds` says the platform serves no native
    /// build of (ADR 0025): installing them would fail the creation on a
    /// build that does not exist. A native creation keeps them all, it has
    /// no pod to fall back on.
    pub fn carried_by_the_pod(mut self, builds: NativeBuilds) -> Self {
        if self.mode == DevMode::Container {
            self.singletons.retain(|singleton| match singleton {
                ProjectSingleton::Typesense => builds.typesense,
                ProjectSingleton::Garage => builds.garage,
                ProjectSingleton::Reverb => true,
            });
        }
        self
    }
}

impl CreateLaravelProjectRequest {
    pub fn service_requirements(&self) -> ServiceRequirements {
        ServiceRequirements {
            datastores: required_datastore_types(self),
            singletons: required_singletons(self),
            outdated_choices: self.outdated_datastore_choices.clone(),
            mode: self.mode,
        }
        .for_mode(self.mode)
    }

    /// The redis-protocol flavour this request asks for, which a Container
    /// creation carries to the first deposit of its pod: the `.env` only
    /// ever says `redis`, and a newborn project has neither a native
    /// instance nor a deposited member to name Valkey (ADR 0025). A queue on
    /// the database, or none at all, writes no cache in the `.env` and
    /// settles nothing.
    pub fn born_cache_engine(&self) -> Option<CacheEngine> {
        match (self.queue_service, self.queue_backend) {
            (QueueService::None, _) | (_, QueueBackend::Database) => None,
            (_, QueueBackend::Redis) => Some(CacheEngine::Redis),
            (_, QueueBackend::Valkey) => Some(CacheEngine::Valkey),
        }
    }

    /// The native service that engine is, `None` under the same condition.
    pub fn cache_service(&self) -> Option<ServiceType> {
        self.born_cache_engine().map(|engine| match engine {
            CacheEngine::Redis => ServiceType::Redis,
            CacheEngine::Valkey => ServiceType::Valkey,
        })
    }
}

impl CreateSymfonyProjectRequest {
    pub fn service_requirements(&self) -> ServiceRequirements {
        ServiceRequirements {
            datastores: self.database.service_type().into_iter().collect(),
            singletons: Vec::new(),
            outdated_choices: self.outdated_datastore_choices.clone(),
            mode: self.mode,
        }
        .for_mode(self.mode)
    }
}

/// External status data gathered by the command layer before calling [build_pre_pipeline_plan].
pub struct ServiceStatusSnapshot {
    pub installed_datastores: Vec<ServiceVersion>,
    pub available_datastores: Vec<AvailableServiceVersion>,
    pub running_datastore_ids: HashSet<String>,
    pub singleton_statuses: Vec<(ProjectSingleton, ServiceRunStatus)>,
}

/// A single datastore install action.
pub struct DatastoreInstallAction {
    pub service_type: ServiceType,
    pub major: String,
}

/// The fully resolved pre-pipeline action plan.
pub struct PrePipelinePlan {
    pub datastore_installs: Vec<DatastoreInstallAction>,
    pub datastore_starts: Vec<String>,
    pub singleton_installs: Vec<ProjectSingleton>,
    pub singleton_starts: Vec<ProjectSingleton>,
}

impl PrePipelinePlan {
    /// The Container-mode plan: no native prerequisite ever runs, the pod
    /// members provide every dependency (review of PR #63).
    pub fn empty() -> Self {
        Self {
            datastore_installs: Vec::new(),
            datastore_starts: Vec::new(),
            singleton_installs: Vec::new(),
            singleton_starts: Vec::new(),
        }
    }

    pub fn step_count(&self) -> u32 {
        self.datastore_installs.len() as u32
            + self.singleton_installs.len() as u32
            + u32::from(self.has_starts())
    }

    pub fn has_starts(&self) -> bool {
        !self.datastore_starts.is_empty() || !self.singleton_starts.is_empty()
    }
}

/// Builds the pre-pipeline plan from the request's requirements and current
/// service status.
///
/// For each required datastore:
/// - Not installed → install latest available
/// - Installed, newer version available → use the outdated user choice
/// - Installed, up to date, stopped → start
/// - Installed, running → nothing
///
/// For each required singleton:
/// - Not installed → install
/// - Stopped → start
/// - Running → nothing
pub fn build_pre_pipeline_plan(
    requirements: &ServiceRequirements,
    status: &ServiceStatusSnapshot,
) -> PrePipelinePlan {
    let mut datastore_installs = Vec::new();
    let mut datastore_starts = Vec::new();

    for service_type in &requirements.datastores {
        let installed: Vec<_> = status
            .installed_datastores
            .iter()
            .filter(|s| s.service_type == *service_type)
            .collect();

        if installed.is_empty() {
            // Not installed → install latest available
            if let Some(latest) = find_latest_available(&status.available_datastores, *service_type)
            {
                datastore_installs.push(DatastoreInstallAction {
                    service_type: *service_type,
                    major: latest,
                });
            }
        } else {
            // Installed, check for user choice on outdated services
            let user_choice = requirements
                .outdated_choices
                .datastores
                .iter()
                .find(|d| d.service_type == *service_type);

            if let Some(choice) = user_choice {
                match &choice.action {
                    DatastoreAction::Install { major } => {
                        datastore_installs.push(DatastoreInstallAction {
                            service_type: *service_type,
                            major: major.clone(),
                        });
                    }
                    DatastoreAction::Start { service_id } => {
                        if !status.running_datastore_ids.contains(service_id) {
                            datastore_starts.push(service_id.clone());
                        }
                    }
                }
            } else if let Some(best) = find_best_installed(&installed)
                && !status.running_datastore_ids.contains(&best.id)
            {
                // No user choice, just ensure best existing is running
                datastore_starts.push(best.id.clone());
            }
        }
    }

    let mut singleton_installs = Vec::new();
    let mut singleton_starts = Vec::new();

    for &singleton in &requirements.singletons {
        let run_status = status
            .singleton_statuses
            .iter()
            .find(|(s, _)| *s == singleton)
            .map(|(_, s)| s)
            .unwrap_or(&ServiceRunStatus::NotInstalled);

        match run_status {
            ServiceRunStatus::NotInstalled => singleton_installs.push(singleton),
            ServiceRunStatus::Stopped => singleton_starts.push(singleton),
            ServiceRunStatus::Running => {}
        }
    }

    PrePipelinePlan {
        datastore_installs,
        datastore_starts,
        singleton_installs,
        singleton_starts,
    }
}

/// Finds the latest available major version for a service type (not already installed).
fn find_latest_available(
    available: &[AvailableServiceVersion],
    service_type: ServiceType,
) -> Option<String> {
    available
        .iter()
        .filter(|a| a.service_type == service_type && !a.is_installed)
        .max_by(|a, b| {
            a.major
                .parse::<u32>()
                .unwrap_or(0)
                .cmp(&b.major.parse::<u32>().unwrap_or(0))
        })
        .map(|a| a.major.clone())
}

/// Finds the best (highest major) installed version.
fn find_best_installed<'a>(installed: &[&'a ServiceVersion]) -> Option<&'a ServiceVersion> {
    installed
        .iter()
        .max_by(|a, b| {
            a.major
                .parse::<u32>()
                .unwrap_or(0)
                .cmp(&b.major.parse::<u32>().unwrap_or(0))
        })
        .copied()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::projects::generation::model::*;

    fn base_request() -> CreateLaravelProjectRequest {
        CreateLaravelProjectRequest {
            directory: "dir".into(),
            project_name: "test".into(),
            php_version: "8.4".into(),
            mode: DevMode::Native,
            database: Database::Sqlite,
            starter_kit: StarterKit::None,
            custom_starter_kit_repo: String::new(),
            authentication: Authentication::Native,
            volt: false,
            testing_framework: TestingFramework::Pest,
            js_package_manager: JsPackageManager::Npm,
            queue_service: QueueService::None,
            queue_backend: QueueBackend::Redis,
            task_scheduler: false,
            reverb: false,
            octane: false,
            scout: false,
            s3_storage: false,
            outdated_datastore_choices: OutdatedDatastoreChoices::default(),
        }
    }

    fn empty_status() -> ServiceStatusSnapshot {
        ServiceStatusSnapshot {
            installed_datastores: Vec::new(),
            available_datastores: Vec::new(),
            running_datastore_ids: HashSet::new(),
            singleton_statuses: Vec::new(),
        }
    }

    #[test]
    fn test_required_datastores_sqlite() {
        let req = base_request();
        assert!(required_datastore_types(&req).is_empty());
    }

    #[test]
    fn test_required_datastores_mysql_with_redis_queue() {
        let mut req = base_request();
        req.database = Database::Mysql;
        req.queue_service = QueueService::Horizon;
        req.queue_backend = QueueBackend::Redis;
        let types = required_datastore_types(&req);
        assert_eq!(types, vec![ServiceType::MySQL, ServiceType::Redis]);
    }

    #[test]
    fn test_required_datastores_queue_database_backend() {
        let mut req = base_request();
        req.queue_service = QueueService::Native;
        req.queue_backend = QueueBackend::Database;
        assert!(required_datastore_types(&req).is_empty());
    }

    #[test]
    fn test_required_singletons() {
        let mut req = base_request();
        assert!(required_singletons(&req).is_empty());

        req.reverb = true;
        req.scout = true;
        req.s3_storage = true;
        assert_eq!(
            required_singletons(&req),
            vec![
                ProjectSingleton::Reverb,
                ProjectSingleton::Typesense,
                ProjectSingleton::Garage
            ]
        );
    }

    fn base_symfony_request() -> CreateSymfonyProjectRequest {
        CreateSymfonyProjectRequest {
            directory: "dir".into(),
            project_name: "test".into(),
            php_version: "8.4".into(),
            mode: DevMode::Native,
            database: Database::Sqlite,
            project_type: SymfonyProjectType::Webapp,
            outdated_datastore_choices: OutdatedDatastoreChoices::default(),
        }
    }

    #[test]
    fn test_symfony_requirements_database_only_no_singletons() {
        let mut req = base_symfony_request();
        assert!(req.service_requirements().datastores.is_empty());

        req.database = Database::Mariadb;
        let requirements = req.service_requirements();
        assert_eq!(requirements.datastores, vec![ServiceType::MariaDB]);
        assert!(requirements.singletons.is_empty());
    }

    #[test]
    fn test_symfony_plan_installs_missing_database() {
        let mut req = base_symfony_request();
        req.database = Database::Postgresql;
        let mut status = empty_status();
        status.available_datastores = vec![AvailableServiceVersion {
            service_type: ServiceType::PostgreSQL,
            category: crate::domain::services::datastore::model::ServiceCategory::Database,
            display_name: "PostgreSQL".into(),
            major: "17".into(),
            latest: "17.2".into(),
            is_installed: false,
        }];
        let plan = build_pre_pipeline_plan(&req.service_requirements(), &status);
        assert_eq!(plan.datastore_installs.len(), 1);
        assert_eq!(plan.datastore_installs[0].major, "17");
        assert_eq!(plan.step_count(), 1);
    }

    #[test]
    fn test_plan_sqlite_no_services() {
        let req = base_request();
        let plan = build_pre_pipeline_plan(&req.service_requirements(), &empty_status());
        assert!(plan.datastore_installs.is_empty());
        assert!(plan.datastore_starts.is_empty());
        assert!(plan.singleton_installs.is_empty());
        assert!(plan.singleton_starts.is_empty());
        assert_eq!(plan.step_count(), 0);
    }

    #[test]
    fn test_plan_missing_datastore_installs_latest() {
        let mut req = base_request();
        req.database = Database::Mysql;
        let mut status = empty_status();
        status.available_datastores = vec![
            AvailableServiceVersion {
                service_type: ServiceType::MySQL,
                category: crate::domain::services::datastore::model::ServiceCategory::Database,
                display_name: "MySQL".into(),
                major: "8".into(),
                latest: "8.0.40".into(),
                is_installed: false,
            },
            AvailableServiceVersion {
                service_type: ServiceType::MySQL,
                category: crate::domain::services::datastore::model::ServiceCategory::Database,
                display_name: "MySQL".into(),
                major: "9".into(),
                latest: "9.1.0".into(),
                is_installed: false,
            },
        ];
        let plan = build_pre_pipeline_plan(&req.service_requirements(), &status);
        assert_eq!(plan.datastore_installs.len(), 1);
        assert_eq!(plan.datastore_installs[0].major, "9");
        assert_eq!(plan.step_count(), 1);
    }

    #[test]
    fn test_plan_installed_running_datastore_no_action() {
        let mut req = base_request();
        req.database = Database::Mysql;
        let mut status = empty_status();
        status.installed_datastores = vec![ServiceVersion {
            id: "mysql-8".into(),
            service_type: ServiceType::MySQL,
            major: "8".into(),
            minor: "8.0.40".into(),
            archive_sha256: "test-archive".into(),
            port: 3306,
            auto_start: true,
            installed_at: String::new(),
        }];
        status.running_datastore_ids.insert("mysql-8".into());
        let plan = build_pre_pipeline_plan(&req.service_requirements(), &status);
        assert!(plan.datastore_installs.is_empty());
        assert!(plan.datastore_starts.is_empty());
        assert_eq!(plan.step_count(), 0);
    }

    #[test]
    fn test_plan_installed_stopped_datastore_starts() {
        let mut req = base_request();
        req.database = Database::Mysql;
        let mut status = empty_status();
        status.installed_datastores = vec![ServiceVersion {
            id: "mysql-8".into(),
            service_type: ServiceType::MySQL,
            major: "8".into(),
            minor: "8.0.40".into(),
            archive_sha256: "test-archive".into(),
            port: 3306,
            auto_start: true,
            installed_at: String::new(),
        }];
        // Not in running_datastore_ids → stopped
        let plan = build_pre_pipeline_plan(&req.service_requirements(), &status);
        assert!(plan.datastore_installs.is_empty());
        assert_eq!(plan.datastore_starts, vec!["mysql-8"]);
        assert_eq!(plan.step_count(), 1); // 1 start step
    }

    #[test]
    fn test_plan_singleton_not_installed() {
        let mut req = base_request();
        req.reverb = true;
        let mut status = empty_status();
        status.singleton_statuses =
            vec![(ProjectSingleton::Reverb, ServiceRunStatus::NotInstalled)];
        let plan = build_pre_pipeline_plan(&req.service_requirements(), &status);
        assert_eq!(plan.singleton_installs, vec![ProjectSingleton::Reverb]);
        assert!(plan.singleton_starts.is_empty());
        assert_eq!(plan.step_count(), 1);
    }

    #[test]
    fn test_plan_singleton_stopped() {
        let mut req = base_request();
        req.scout = true;
        let mut status = empty_status();
        status.singleton_statuses = vec![(ProjectSingleton::Typesense, ServiceRunStatus::Stopped)];
        let plan = build_pre_pipeline_plan(&req.service_requirements(), &status);
        assert!(plan.singleton_installs.is_empty());
        assert_eq!(plan.singleton_starts, vec![ProjectSingleton::Typesense]);
        assert_eq!(plan.step_count(), 1);
    }

    #[test]
    fn test_plan_singleton_running_no_action() {
        let mut req = base_request();
        req.reverb = true;
        let mut status = empty_status();
        status.singleton_statuses = vec![(ProjectSingleton::Reverb, ServiceRunStatus::Running)];
        let plan = build_pre_pipeline_plan(&req.service_requirements(), &status);
        assert!(plan.singleton_installs.is_empty());
        assert!(plan.singleton_starts.is_empty());
        assert_eq!(plan.step_count(), 0);
    }

    #[test]
    fn a_container_creation_plans_the_shared_singletons_and_no_datastore() {
        // The pod carries the database and the cache, so no native
        // datastore is ever provisioned for a Container-mode project
        // (ADR 0016). The shared services are native in either mode and the
        // pod reaches them on the host gateway (ADR 0025), so they are
        // provisioned exactly like a native creation would.
        let mut req = base_request();
        req.mode = DevMode::Container;
        req.database = Database::Mysql;
        req.queue_service = QueueService::Horizon;
        req.queue_backend = QueueBackend::Redis;
        req.reverb = true;
        req.scout = true;
        let mut status = empty_status();
        status.available_datastores = vec![AvailableServiceVersion {
            service_type: ServiceType::MySQL,
            category: crate::domain::services::datastore::model::ServiceCategory::Database,
            display_name: "MySQL".into(),
            major: "9".into(),
            latest: "9.1.0".into(),
            is_installed: false,
        }];
        status.singleton_statuses = vec![
            (ProjectSingleton::Reverb, ServiceRunStatus::NotInstalled),
            (ProjectSingleton::Typesense, ServiceRunStatus::Stopped),
        ];

        let plan = build_pre_pipeline_plan(&req.service_requirements(), &status);
        assert!(plan.datastore_installs.is_empty());
        assert!(plan.datastore_starts.is_empty());
        assert_eq!(plan.singleton_installs, vec![ProjectSingleton::Reverb]);
        assert_eq!(plan.singleton_starts, vec![ProjectSingleton::Typesense]);
    }

    #[test]
    fn a_container_creation_owes_the_natives_no_service_its_pod_will_carry() {
        // Where the platform serves no native Typesense or Garage, the pod
        // carries them as members (ADR 0025): a plan that still installed
        // them would fail the creation on a build that does not exist,
        // before the pod that replaces it is ever deposited. Reverb has a
        // native build everywhere and stays.
        use crate::domain::services::mode::native_plan::NativeBuilds;
        let mut req = base_request();
        req.mode = DevMode::Container;
        req.reverb = true;
        req.scout = true;
        req.s3_storage = true;
        let no_shared_build = NativeBuilds {
            typesense: false,
            garage: false,
            ..NativeBuilds::all_served()
        };

        let carried = req
            .service_requirements()
            .carried_by_the_pod(no_shared_build);
        assert_eq!(carried.singletons, vec![ProjectSingleton::Reverb]);

        // Where both builds are served, nothing changes.
        let served = req
            .service_requirements()
            .carried_by_the_pod(NativeBuilds::all_served());
        assert_eq!(
            served.singletons,
            vec![
                ProjectSingleton::Reverb,
                ProjectSingleton::Typesense,
                ProjectSingleton::Garage
            ]
        );

        // A native creation has no pod to carry anything: the missing build
        // stays the failure it is.
        req.mode = DevMode::Native;
        let native = req
            .service_requirements()
            .carried_by_the_pod(no_shared_build);
        assert_eq!(native.singletons.len(), 3);
    }

    #[test]
    fn a_request_created_in_container_mode_requires_no_datastore_by_itself() {
        // The mode travels on the request, so the request alone decides: no
        // caller has to remember to strip the datastores.
        let mut laravel = base_request();
        laravel.mode = DevMode::Container;
        laravel.database = Database::Mysql;
        laravel.queue_service = QueueService::Horizon;
        laravel.queue_backend = QueueBackend::Redis;
        laravel.reverb = true;
        let requirements = laravel.service_requirements();
        assert!(requirements.datastores.is_empty());
        assert_eq!(requirements.singletons, vec![ProjectSingleton::Reverb]);

        let mut status = empty_status();
        status.available_datastores = vec![AvailableServiceVersion {
            service_type: ServiceType::MySQL,
            category: crate::domain::services::datastore::model::ServiceCategory::Database,
            display_name: "MySQL".into(),
            major: "9".into(),
            latest: "9.1.0".into(),
            is_installed: false,
        }];
        let plan = build_pre_pipeline_plan(&requirements, &status);
        assert!(plan.datastore_installs.is_empty());
        assert!(plan.datastore_starts.is_empty());

        let symfony = CreateSymfonyProjectRequest {
            directory: "dir".into(),
            project_name: "test".into(),
            php_version: "8.4".into(),
            mode: DevMode::Container,
            database: Database::Postgresql,
            project_type: SymfonyProjectType::Webapp,
            outdated_datastore_choices: OutdatedDatastoreChoices::default(),
        };
        assert!(symfony.service_requirements().datastores.is_empty());

        // The same requests in Native mode keep their datastores.
        laravel.mode = DevMode::Native;
        assert!(!laravel.service_requirements().datastores.is_empty());
    }

    #[test]
    fn test_plan_combined_step_count() {
        let mut req = base_request();
        req.database = Database::Mysql;
        req.reverb = true;
        req.scout = true;
        let mut status = empty_status();
        // MySQL not installed, available → +1 install
        status.available_datastores = vec![AvailableServiceVersion {
            service_type: ServiceType::MySQL,
            category: crate::domain::services::datastore::model::ServiceCategory::Database,
            display_name: "MySQL".into(),
            major: "9".into(),
            latest: "9.1.0".into(),
            is_installed: false,
        }];
        // Reverb not installed → +1 install
        // Typesense stopped → +1 start
        status.singleton_statuses = vec![
            (ProjectSingleton::Reverb, ServiceRunStatus::NotInstalled),
            (ProjectSingleton::Typesense, ServiceRunStatus::Stopped),
        ];

        let plan = build_pre_pipeline_plan(&req.service_requirements(), &status);
        // mysql_install(1) + reverb_install(1) + starts(1 grouped for typesense)
        assert_eq!(plan.step_count(), 3);
    }
}
