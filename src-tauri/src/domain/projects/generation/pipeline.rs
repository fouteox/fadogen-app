use crate::shared::constants::events;
use crate::shared::event_emitter::EventEmitter;
use crate::shared::events::ProjectGenerationProgress;
use sqlx::SqlitePool;
use std::path::{Path, PathBuf};

use super::model::{CreateLaravelProjectRequest, Database, TestingFramework};
use super::steps::{
    env_config, env_sync, git_init, js_deps, migrations, packages, post_install, proxies, scaffold,
    testing,
};

type Result<T> = crate::domain::projects::error::Result<T>;

/// Computes the list of active step names based on the project request.
fn compute_active_steps(request: &CreateLaravelProjectRequest) -> Vec<&'static str> {
    let mut steps = vec![
        "creatingProject",
        "postInstall",
        "installingJsDeps",
        "configuringEnvironment",
        "runningMigrations",
    ];
    if request.testing_framework == TestingFramework::Pest {
        steps.push("configuringTests");
    }
    if request.has_optional_packages() {
        steps.push("installingPackages");
    }
    steps.push("configuringProxies");
    steps.push("syncingEnv");
    steps.push("initializingGit");
    steps
}

/// Resolved ports for installed services, read from DB before pipeline starts.
/// Named `EnvServicePorts` to distinguish from `core::ports::ServicePorts` (used for Caddyfile).
#[derive(Debug, Clone)]
pub struct EnvServicePorts {
    pub db_port: Option<u16>,
    pub redis_port: Option<u16>,
}

/// Resolves DB and Redis ports from installed datastore services.
pub async fn resolve_env_service_ports(
    db: &SqlitePool,
    request: &CreateLaravelProjectRequest,
) -> EnvServicePorts {
    use crate::domain::services::datastore::model::ServiceType;
    use crate::domain::services::datastore::repository as datastore_repo;

    let services = datastore_repo::get_all_services(db).await.ok();
    let db_service_type = match request.database {
        Database::Sqlite => None,
        Database::Mysql => Some(ServiceType::MySQL),
        Database::Mariadb => Some(ServiceType::MariaDB),
        Database::Postgresql => Some(ServiceType::PostgreSQL),
    };
    let db_port = db_service_type.and_then(|st| {
        services
            .as_ref()?
            .iter()
            .find(|s| s.service_type == st)
            .map(|s| s.port)
    });
    let redis_port = services.as_ref().and_then(|svcs| {
        svcs.iter()
            .find(|s| s.service_type == ServiceType::Redis || s.service_type == ServiceType::Valkey)
            .map(|s| s.port)
    });
    EnvServicePorts {
        db_port,
        redis_port,
    }
}

/// Emits a progress event for project generation.
/// `current_step` is 1-based, `total_steps` is the total number of steps.
pub fn emit_generation_progress(
    emitter: &EventEmitter,
    step: &str,
    current_step: u32,
    total_steps: u32,
) {
    let progress = if total_steps == 0 {
        0.0
    } else {
        f64::from(current_step - 1) / f64::from(total_steps) * 100.0
    };
    emitter.emit_serialized(
        events::PROJECT_GENERATION_PROGRESS,
        &ProjectGenerationProgress {
            step: step.to_string(),
            progress,
            current_step,
            total_steps,
        },
    );
}

pub struct LaravelPipeline {
    request: CreateLaravelProjectRequest,
    emitter: EventEmitter,
    service_ports: EnvServicePorts,
    active_steps: Vec<&'static str>,
    /// Offset for step numbering to account for pre-pipeline steps (bun, service installs, starts).
    step_offset: u32,
}

impl LaravelPipeline {
    pub fn new(
        request: CreateLaravelProjectRequest,
        emitter: EventEmitter,
        service_ports: EnvServicePorts,
        step_offset: u32,
    ) -> Self {
        let active_steps = compute_active_steps(&request);
        Self {
            request,
            emitter,
            service_ports,
            active_steps,
            step_offset,
        }
    }

    /// Computes the pipeline step count without constructing a full pipeline.
    pub fn step_count(request: &CreateLaravelProjectRequest) -> u32 {
        compute_active_steps(request).len() as u32
    }

    /// Runs all pipeline steps. On failure, cleans up the project directory.
    pub async fn run(&self, parent_dir: &Path) -> Result<PathBuf> {
        log::info!(
            "[Generation] Creating Laravel project '{}' (PHP {}, js_pm={:?}, scheduler={})",
            self.request.project_name,
            self.request.php_version,
            self.request.js_package_manager,
            self.request.task_scheduler,
        );
        let project_path = parent_dir.join(&self.request.project_name);

        match self.run_steps(parent_dir, &project_path).await {
            Ok(()) => Ok(project_path),
            Err(e) => {
                log::error!("[Generation] Pipeline failed: {e}");
                if project_path.exists() {
                    log::warn!(
                        "[Generation] Cleaning up failed project at {}",
                        project_path.display()
                    );
                    let _ = tokio::fs::remove_dir_all(&project_path).await;
                }
                Err(e)
            }
        }
    }

    async fn run_steps(&self, parent_dir: &Path, project_path: &Path) -> Result<()> {
        let total = self.active_steps.len() as u32;
        let mut step_index: u32 = 0;

        // Helper: only run a step if it's in the active list
        macro_rules! run_step {
            ($name:expr, $body:expr) => {
                if self.active_steps.contains(&$name) {
                    self.emit_progress($name, step_index, total);
                    $body;
                    step_index += 1;
                }
            };
        }

        run_step!("creatingProject", {
            scaffold::scaffold(&self.request, parent_dir, &self.emitter).await?;
        });

        run_step!("postInstall", {
            post_install::post_install(&self.request, project_path, &self.emitter).await?;
        });

        run_step!("installingJsDeps", {
            js_deps::install_js_deps(&self.request, project_path, &self.emitter).await?;
        });

        run_step!("configuringEnvironment", {
            env_config::configure_env(&self.request, &self.service_ports, project_path).await?;
        });

        run_step!("runningMigrations", {
            migrations::run_migrations(&self.request.php_version, project_path, &self.emitter)
                .await?;
        });

        run_step!("configuringTests", {
            testing::configure_testing(&self.request, project_path, &self.emitter).await?;
        });

        run_step!("installingPackages", {
            packages::install_packages(&self.request, project_path, &self.emitter).await?;
        });

        run_step!("configuringProxies", {
            proxies::configure_trusted_proxies(project_path).await?;
        });

        run_step!("syncingEnv", {
            env_sync::sync_env_example(project_path).await?;
        });

        run_step!("initializingGit", {
            git_init::git_init(project_path, &self.emitter).await?;
        });
        let _ = step_index;

        self.emit_progress("complete", total, total);
        Ok(())
    }

    fn emit_progress(&self, step: &str, current: u32, total: u32) {
        emit_generation_progress(
            &self.emitter,
            step,
            self.step_offset + current + 1,
            self.step_offset + total,
        );
    }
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

    #[test]
    fn test_dynamic_steps_default() {
        let req = base_request();
        let steps = compute_active_steps(&req);
        // Pest is selected → configuringTests included
        // No optional packages → installingPackages excluded
        assert!(steps.contains(&"creatingProject"));
        assert!(steps.contains(&"configuringTests"));
        assert!(!steps.contains(&"installingPackages"));
        assert!(!steps.contains(&"installingBun"));
        assert_eq!(steps.len(), 9);
    }

    #[test]
    fn test_dynamic_steps_phpunit_no_packages() {
        let mut req = base_request();
        req.testing_framework = TestingFramework::Phpunit;
        let steps = compute_active_steps(&req);
        assert!(!steps.contains(&"configuringTests"));
        assert!(!steps.contains(&"installingPackages"));
        assert_eq!(steps.len(), 8);
    }

    #[test]
    fn test_dynamic_steps_with_packages() {
        let mut req = base_request();
        req.reverb = true;
        let steps = compute_active_steps(&req);
        assert!(steps.contains(&"installingPackages"));
        assert_eq!(steps.len(), 10);
    }

    #[test]
    fn test_dynamic_steps_all_features() {
        let mut req = base_request();
        req.reverb = true;
        req.octane = true;
        req.scout = true;
        req.s3_storage = true;
        let steps = compute_active_steps(&req);
        assert_eq!(steps.len(), 10);
    }

    #[test]
    fn test_progress_calculation() {
        // After 3 of 10 steps: progress = 3/10 * 100 = 30%
        let progress = f64::from(3u32) / f64::from(10u32) * 100.0;
        assert!((progress - 30.0).abs() < f64::EPSILON);
    }
}
