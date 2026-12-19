use crate::domain::services::datastore::model::ServiceType;
use serde::Deserialize;

// =============================================================================
// Outdated datastore user choices (only part of the request the frontend decides)
// =============================================================================

/// User choices for outdated datastores. The backend determines all other
/// pre-pipeline actions (missing services, singletons) automatically.
#[derive(Debug, Clone, Default, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct OutdatedDatastoreChoices {
    pub datastores: Vec<DatastoreSetup>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DatastoreSetup {
    pub service_type: ServiceType,
    pub action: DatastoreAction,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum DatastoreAction {
    Start { service_id: String },
    Install { major: String },
}

// =============================================================================
// Project creation request types
// =============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum Database {
    Sqlite,
    Mysql,
    Mariadb,
    Postgresql,
}

impl Database {
    /// The datastore service type backing this choice, `None` for SQLite.
    pub fn service_type(self) -> Option<ServiceType> {
        match self {
            Self::Sqlite => None,
            Self::Mysql => Some(ServiceType::MySQL),
            Self::Mariadb => Some(ServiceType::MariaDB),
            Self::Postgresql => Some(ServiceType::PostgreSQL),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum StarterKit {
    None,
    React,
    Vue,
    Livewire,
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum Authentication {
    Native,
    Workos,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum TestingFramework {
    Pest,
    Phpunit,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum JsPackageManager {
    Npm,
    Pnpm,
    Yarn,
    Bun,
}

impl JsPackageManager {
    /// Returns the lockfile name used by this package manager.
    /// vp detects the PM from an empty lockfile and auto-sets `packageManager`
    /// in package.json. Bun rejects empty lockfiles, so we signal its choice
    /// via the `packageManager` field instead (see [`post_install`]).
    pub fn lockfile_name(&self) -> Option<&'static str> {
        match self {
            Self::Npm => Some("package-lock.json"),
            Self::Pnpm => Some("pnpm-lock.yaml"),
            Self::Yarn => Some("yarn.lock"),
            Self::Bun => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum QueueService {
    None,
    Native,
    Horizon,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum QueueBackend {
    Redis,
    Valkey,
    Database,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CreateLaravelProjectRequest {
    pub directory: String,
    pub project_name: String,
    pub php_version: String,
    /// The mode the project is created in, chosen on the form (ADR 0025).
    pub mode: crate::domain::projects::DevMode,
    pub database: Database,
    pub starter_kit: StarterKit,
    pub custom_starter_kit_repo: String,
    pub authentication: Authentication,
    pub volt: bool,
    pub testing_framework: TestingFramework,
    pub js_package_manager: JsPackageManager,
    pub queue_service: QueueService,
    pub queue_backend: QueueBackend,
    pub task_scheduler: bool,
    pub reverb: bool,
    pub octane: bool,
    pub scout: bool,
    pub s3_storage: bool,
    #[serde(default)]
    pub outdated_datastore_choices: OutdatedDatastoreChoices,
}

impl CreateLaravelProjectRequest {
    /// Validates untrusted fields received over IPC before they are used to
    /// build filesystem paths or process arguments.
    pub fn validate(&self) -> crate::domain::projects::error::Result<()> {
        crate::domain::projects::model::validate_project_name(&self.project_name)?;
        if self.queue_service == QueueService::Horizon
            && self.queue_backend == QueueBackend::Database
        {
            return Err(crate::domain::projects::error::ProjectError::InvalidInput(
                "Horizon requires Redis or Valkey".into(),
            ));
        }
        if self.starter_kit == StarterKit::Custom {
            crate::domain::projects::model::validate_custom_starter_kit_repo(
                &self.custom_starter_kit_repo,
            )?;
        }
        Ok(())
    }

    /// Returns the Composer package specifier and whether `--stability=dev` is required.
    pub fn resolve_composer_package(&self) -> (&str, bool) {
        match self.starter_kit {
            StarterKit::None => ("laravel/laravel:^12", false),
            StarterKit::React => match self.authentication {
                Authentication::Native => ("laravel/react-starter-kit", true),
                Authentication::Workos => ("laravel/react-starter-kit:dev-workos", true),
            },
            StarterKit::Vue => match self.authentication {
                Authentication::Native => ("laravel/vue-starter-kit", true),
                Authentication::Workos => ("laravel/vue-starter-kit:dev-workos", true),
            },
            StarterKit::Livewire => match self.authentication {
                Authentication::Workos => ("laravel/livewire-starter-kit:dev-workos", true),
                Authentication::Native if self.volt => {
                    ("laravel/livewire-starter-kit:dev-components", true)
                }
                Authentication::Native => ("laravel/livewire-starter-kit", true),
            },
            StarterKit::Custom => (&self.custom_starter_kit_repo, true),
        }
    }

    pub fn has_starter_kit(&self) -> bool {
        self.starter_kit != StarterKit::None
    }

    pub fn has_optional_packages(&self) -> bool {
        self.queue_service == QueueService::Horizon
            || self.reverb
            || self.octane
            || self.scout
            || self.s3_storage
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum SymfonyProjectType {
    Webapp,
    Api,
    Microservice,
}

impl SymfonyProjectType {
    /// Whether the scaffold adds the `webapp` pack on top of the bare
    /// skeleton. Per the Symfony setup docs, the pack is the only difference
    /// between a traditional web application and a microservice/API/console
    /// project.
    pub fn installs_webapp_pack(self) -> bool {
        matches!(self, Self::Webapp)
    }
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CreateSymfonyProjectRequest {
    pub directory: String,
    pub project_name: String,
    pub php_version: String,
    /// The mode the project is created in, chosen on the form (ADR 0025).
    pub mode: crate::domain::projects::DevMode,
    pub database: Database,
    pub project_type: SymfonyProjectType,
    #[serde(default)]
    pub outdated_datastore_choices: OutdatedDatastoreChoices,
}

impl CreateSymfonyProjectRequest {
    /// Validates untrusted fields received over IPC before they are used to
    /// build filesystem paths or process arguments.
    pub fn validate(&self) -> crate::domain::projects::error::Result<()> {
        crate::domain::projects::model::validate_project_name(&self.project_name)
    }
}

#[cfg(test)]
pub(crate) mod fixtures {
    use super::*;
    pub(crate) fn base_request() -> CreateLaravelProjectRequest {
        CreateLaravelProjectRequest {
            directory: "dir".into(),
            project_name: "test".into(),
            php_version: "8.4".into(),
            mode: crate::domain::projects::DevMode::Native,
            database: Database::Sqlite,
            starter_kit: StarterKit::None,
            custom_starter_kit_repo: String::new(),
            authentication: Authentication::Native,
            volt: false,
            testing_framework: TestingFramework::Pest,
            js_package_manager: JsPackageManager::Bun,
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

    pub(crate) fn base_symfony_request() -> CreateSymfonyProjectRequest {
        CreateSymfonyProjectRequest {
            directory: "dir".into(),
            project_name: "test".into(),
            php_version: "8.4".into(),
            mode: crate::domain::projects::DevMode::Native,
            database: Database::Sqlite,
            project_type: SymfonyProjectType::Webapp,
            outdated_datastore_choices: OutdatedDatastoreChoices::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fixtures::{base_request, base_symfony_request};
    use super::*;

    #[test]
    fn horizon_rejects_the_database_queue_even_when_the_form_is_bypassed() {
        let mut req = base_request();
        req.queue_backend = QueueBackend::Database;
        req.queue_service = QueueService::Horizon;
        assert!(req.validate().is_err());
        req.queue_service = QueueService::Native;
        assert!(req.validate().is_ok());
    }

    #[test]
    fn test_resolve_composer_package_none() {
        let req = base_request();
        assert_eq!(
            req.resolve_composer_package(),
            ("laravel/laravel:^12", false)
        );
    }

    #[test]
    fn test_resolve_composer_package_react_native() {
        let mut req = base_request();
        req.starter_kit = StarterKit::React;
        req.authentication = Authentication::Native;
        assert_eq!(
            req.resolve_composer_package(),
            ("laravel/react-starter-kit", true)
        );
    }

    #[test]
    fn test_resolve_composer_package_react_workos() {
        let mut req = base_request();
        req.starter_kit = StarterKit::React;
        req.authentication = Authentication::Workos;
        assert_eq!(
            req.resolve_composer_package(),
            ("laravel/react-starter-kit:dev-workos", true)
        );
    }

    #[test]
    fn test_resolve_composer_package_vue_native() {
        let mut req = base_request();
        req.starter_kit = StarterKit::Vue;
        req.authentication = Authentication::Native;
        assert_eq!(
            req.resolve_composer_package(),
            ("laravel/vue-starter-kit", true)
        );
    }

    #[test]
    fn test_resolve_composer_package_vue_workos() {
        let mut req = base_request();
        req.starter_kit = StarterKit::Vue;
        req.authentication = Authentication::Workos;
        assert_eq!(
            req.resolve_composer_package(),
            ("laravel/vue-starter-kit:dev-workos", true)
        );
    }

    #[test]
    fn test_resolve_composer_package_livewire_native_no_volt() {
        let mut req = base_request();
        req.starter_kit = StarterKit::Livewire;
        req.authentication = Authentication::Native;
        req.volt = false;
        assert_eq!(
            req.resolve_composer_package(),
            ("laravel/livewire-starter-kit", true)
        );
    }

    #[test]
    fn test_resolve_composer_package_livewire_native_volt() {
        let mut req = base_request();
        req.starter_kit = StarterKit::Livewire;
        req.authentication = Authentication::Native;
        req.volt = true;
        assert_eq!(
            req.resolve_composer_package(),
            ("laravel/livewire-starter-kit:dev-components", true)
        );
    }

    #[test]
    fn test_resolve_composer_package_livewire_workos() {
        let mut req = base_request();
        req.starter_kit = StarterKit::Livewire;
        req.authentication = Authentication::Workos;
        assert_eq!(
            req.resolve_composer_package(),
            ("laravel/livewire-starter-kit:dev-workos", true)
        );
    }

    #[test]
    fn test_resolve_composer_package_custom() {
        let mut req = base_request();
        req.starter_kit = StarterKit::Custom;
        req.custom_starter_kit_repo = "my-org/my-starter:^1.0".into();
        assert_eq!(
            req.resolve_composer_package(),
            ("my-org/my-starter:^1.0", true)
        );
    }

    #[test]
    fn test_has_optional_packages_none() {
        let req = base_request();
        assert!(!req.has_optional_packages());
    }

    #[test]
    fn test_has_optional_packages_horizon() {
        let mut req = base_request();
        req.queue_service = QueueService::Horizon;
        assert!(req.has_optional_packages());
    }

    #[test]
    fn test_has_optional_packages_reverb() {
        let mut req = base_request();
        req.reverb = true;
        assert!(req.has_optional_packages());
    }

    #[test]
    fn test_has_optional_packages_s3() {
        let mut req = base_request();
        req.s3_storage = true;
        assert!(req.has_optional_packages());
    }

    #[test]
    fn test_symfony_validate_accepts_safe_name() {
        assert!(base_symfony_request().validate().is_ok());
    }

    #[test]
    fn test_symfony_validate_rejects_unsafe_names() {
        // Same IPC trust boundary as the Laravel request: the name reaches
        // composer argv and filesystem paths.
        for name in ["../evil", "-rf", "", "foo/bar"] {
            let mut req = base_symfony_request();
            req.project_name = name.into();
            assert!(req.validate().is_err(), "name {name:?} must be rejected");
        }
    }

    #[test]
    fn test_symfony_webapp_pack_only_for_webapp() {
        assert!(SymfonyProjectType::Webapp.installs_webapp_pack());
        assert!(!SymfonyProjectType::Api.installs_webapp_pack());
        assert!(!SymfonyProjectType::Microservice.installs_webapp_pack());
    }

    #[test]
    fn test_has_starter_kit() {
        let mut req = base_request();
        assert!(!req.has_starter_kit());

        req.starter_kit = StarterKit::React;
        assert!(req.has_starter_kit());

        req.starter_kit = StarterKit::Vue;
        assert!(req.has_starter_kit());

        req.starter_kit = StarterKit::Livewire;
        assert!(req.has_starter_kit());

        req.starter_kit = StarterKit::Custom;
        assert!(req.has_starter_kit());
    }
}
