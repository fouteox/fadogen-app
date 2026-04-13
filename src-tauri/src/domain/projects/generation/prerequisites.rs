use std::collections::HashSet;

use crate::domain::services::datastore::model::{
    AvailableServiceVersion, ServiceType, ServiceVersion,
};
use crate::domain::services::singleton::ServiceRunStatus;

use super::model::{
    CreateLaravelProjectRequest, Database, DatastoreAction, QueueBackend, QueueService,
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
    if request.queue_service != QueueService::None
        && request.queue_backend != QueueBackend::Database
    {
        match request.queue_backend {
            QueueBackend::Redis => types.push(ServiceType::Redis),
            QueueBackend::Valkey => types.push(ServiceType::Valkey),
            QueueBackend::Database => {}
        }
    }
    types
}

/// Determines which singleton services are required by the project request.
pub fn required_singleton_ids(request: &CreateLaravelProjectRequest) -> Vec<&'static str> {
    let mut ids = Vec::new();
    if request.reverb {
        ids.push("reverb");
    }
    if request.scout {
        ids.push("typesense");
    }
    if request.s3_storage {
        ids.push("garage");
    }
    ids
}

/// External status data gathered by the command layer before calling [build_pre_pipeline_plan].
pub struct ServiceStatusSnapshot {
    pub installed_datastores: Vec<ServiceVersion>,
    pub available_datastores: Vec<AvailableServiceVersion>,
    pub running_datastore_ids: HashSet<String>,
    pub singleton_statuses: Vec<(&'static str, ServiceRunStatus)>,
    pub bun_installed: bool,
}

/// A single datastore install action.
pub struct DatastoreInstallAction {
    pub service_type: ServiceType,
    pub major: String,
}

/// The fully resolved pre-pipeline action plan.
pub struct PrePipelinePlan {
    pub install_bun: bool,
    pub datastore_installs: Vec<DatastoreInstallAction>,
    pub datastore_starts: Vec<String>,
    pub singleton_installs: Vec<&'static str>,
    pub singleton_starts: Vec<&'static str>,
}

impl PrePipelinePlan {
    pub fn step_count(&self) -> u32 {
        u32::from(self.install_bun)
            + self.datastore_installs.len() as u32
            + self.singleton_installs.len() as u32
            + u32::from(self.has_starts())
    }

    pub fn has_starts(&self) -> bool {
        !self.datastore_starts.is_empty() || !self.singleton_starts.is_empty()
    }
}

/// Builds the pre-pipeline plan from the request and current service status.
///
/// For each required datastore:
/// - Not installed → install latest available
/// - Installed, newer version available → use `outdated_datastore_choices` user choice
/// - Installed, up to date, stopped → start
/// - Installed, running → nothing
///
/// For each required singleton:
/// - Not installed → install
/// - Stopped → start
/// - Running → nothing
pub fn build_pre_pipeline_plan(
    request: &CreateLaravelProjectRequest,
    status: &ServiceStatusSnapshot,
) -> PrePipelinePlan {
    let required_ds = required_datastore_types(request);
    let required_singletons = required_singleton_ids(request);

    let mut datastore_installs = Vec::new();
    let mut datastore_starts = Vec::new();

    for service_type in &required_ds {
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
            // Installed — check for user choice on outdated services
            let user_choice = request
                .outdated_datastore_choices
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

    for singleton_id in &required_singletons {
        let run_status = status
            .singleton_statuses
            .iter()
            .find(|(id, _)| id == singleton_id)
            .map(|(_, s)| s)
            .unwrap_or(&ServiceRunStatus::NotInstalled);

        match run_status {
            ServiceRunStatus::NotInstalled => singleton_installs.push(*singleton_id),
            ServiceRunStatus::Stopped => singleton_starts.push(*singleton_id),
            ServiceRunStatus::Running => {}
        }
    }

    PrePipelinePlan {
        install_bun: !status.bun_installed
            && request.js_package_manager == super::model::JsPackageManager::Bun,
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
            bun_installed: false,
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
        assert!(required_singleton_ids(&req).is_empty());

        req.reverb = true;
        req.scout = true;
        req.s3_storage = true;
        assert_eq!(
            required_singleton_ids(&req),
            vec!["reverb", "typesense", "garage"]
        );
    }

    #[test]
    fn test_plan_sqlite_no_services() {
        let req = base_request();
        let plan = build_pre_pipeline_plan(&req, &empty_status());
        assert!(!plan.install_bun);
        assert!(plan.datastore_installs.is_empty());
        assert!(plan.datastore_starts.is_empty());
        assert!(plan.singleton_installs.is_empty());
        assert!(plan.singleton_starts.is_empty());
        assert_eq!(plan.step_count(), 0);
    }

    #[test]
    fn test_plan_bun_needed() {
        let mut req = base_request();
        req.js_package_manager = JsPackageManager::Bun;
        let plan = build_pre_pipeline_plan(&req, &empty_status());
        assert!(plan.install_bun);
        assert_eq!(plan.step_count(), 1);
    }

    #[test]
    fn test_plan_bun_already_installed() {
        let mut req = base_request();
        req.js_package_manager = JsPackageManager::Bun;
        let mut status = empty_status();
        status.bun_installed = true;
        let plan = build_pre_pipeline_plan(&req, &status);
        assert!(!plan.install_bun);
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
        let plan = build_pre_pipeline_plan(&req, &status);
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
            port: 3306,
            auto_start: true,
            installed_at: String::new(),
        }];
        status.running_datastore_ids.insert("mysql-8".into());
        let plan = build_pre_pipeline_plan(&req, &status);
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
            port: 3306,
            auto_start: true,
            installed_at: String::new(),
        }];
        // Not in running_datastore_ids → stopped
        let plan = build_pre_pipeline_plan(&req, &status);
        assert!(plan.datastore_installs.is_empty());
        assert_eq!(plan.datastore_starts, vec!["mysql-8"]);
        assert_eq!(plan.step_count(), 1); // 1 start step
    }

    #[test]
    fn test_plan_singleton_not_installed() {
        let mut req = base_request();
        req.reverb = true;
        let mut status = empty_status();
        status.singleton_statuses = vec![("reverb", ServiceRunStatus::NotInstalled)];
        let plan = build_pre_pipeline_plan(&req, &status);
        assert_eq!(plan.singleton_installs, vec!["reverb"]);
        assert!(plan.singleton_starts.is_empty());
        assert_eq!(plan.step_count(), 1);
    }

    #[test]
    fn test_plan_singleton_stopped() {
        let mut req = base_request();
        req.scout = true;
        let mut status = empty_status();
        status.singleton_statuses = vec![("typesense", ServiceRunStatus::Stopped)];
        let plan = build_pre_pipeline_plan(&req, &status);
        assert!(plan.singleton_installs.is_empty());
        assert_eq!(plan.singleton_starts, vec!["typesense"]);
        assert_eq!(plan.step_count(), 1);
    }

    #[test]
    fn test_plan_singleton_running_no_action() {
        let mut req = base_request();
        req.reverb = true;
        let mut status = empty_status();
        status.singleton_statuses = vec![("reverb", ServiceRunStatus::Running)];
        let plan = build_pre_pipeline_plan(&req, &status);
        assert!(plan.singleton_installs.is_empty());
        assert!(plan.singleton_starts.is_empty());
        assert_eq!(plan.step_count(), 0);
    }

    #[test]
    fn test_plan_combined_step_count() {
        let mut req = base_request();
        req.js_package_manager = JsPackageManager::Bun;
        req.database = Database::Mysql;
        req.reverb = true;
        req.scout = true;
        let mut status = empty_status();
        // Bun not installed → +1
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
            ("reverb", ServiceRunStatus::NotInstalled),
            ("typesense", ServiceRunStatus::Stopped),
        ];

        let plan = build_pre_pipeline_plan(&req, &status);
        // bun(1) + mysql_install(1) + reverb_install(1) + starts(1 grouped for typesense)
        assert_eq!(plan.step_count(), 4);
    }
}
