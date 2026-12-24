use super::*;

/// A single pipeline step. The ordered list [`STEP_ORDER`] together with
/// [`Step::is_active`] is the one source of truth for which steps run, in what
/// order, and how many, both the progress count and the executor derive from
/// them, so they cannot drift out of sync.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    CreatingProject,
    PostInstall,
    InstallingJsDeps,
    RunningKitHooks,
    ConfiguringEnvironment,
    CreatingDatabase,
    RunningMigrations,
    ConfiguringTests,
    InstallingPackages,
    ConfiguringProxies,
    SyncingEnv,
    InitializingGit,
}

/// Canonical execution order of all steps.
const STEP_ORDER: [Step; 12] = [
    Step::CreatingProject,
    Step::PostInstall,
    Step::InstallingJsDeps,
    Step::RunningKitHooks,
    Step::ConfiguringEnvironment,
    Step::CreatingDatabase,
    Step::RunningMigrations,
    Step::ConfiguringTests,
    Step::InstallingPackages,
    Step::ConfiguringProxies,
    Step::SyncingEnv,
    Step::InitializingGit,
];

impl Step {
    /// The i18n key emitted as the progress step identifier.
    fn name(self) -> &'static str {
        match self {
            Step::CreatingProject => "creatingProject",
            Step::PostInstall => "postInstall",
            Step::InstallingJsDeps => "installingJsDeps",
            Step::RunningKitHooks => "runningKitHooks",
            Step::ConfiguringEnvironment => "configuringEnvironment",
            Step::CreatingDatabase => "creatingDatabase",
            Step::RunningMigrations => "runningMigrations",
            Step::ConfiguringTests => "configuringTests",
            Step::InstallingPackages => "installingPackages",
            Step::ConfiguringProxies => "configuringProxies",
            Step::SyncingEnv => "syncingEnv",
            Step::InitializingGit => "initializingGit",
        }
    }

    /// Whether this step runs for the given request.
    fn is_active(self, request: &CreateLaravelProjectRequest) -> bool {
        match self {
            Step::RunningKitHooks => request.has_starter_kit(),
            Step::CreatingDatabase => request.database != Database::Sqlite,
            Step::ConfiguringTests => request.testing_framework == TestingFramework::Pest,
            Step::InstallingPackages => request.has_optional_packages(),
            _ => true,
        }
    }
}

fn active_steps(request: &CreateLaravelProjectRequest) -> Vec<Step> {
    STEP_ORDER
        .into_iter()
        .filter(|step| step.is_active(request))
        .collect()
}

#[cfg(test)]
pub(super) fn compute_active_steps(request: &CreateLaravelProjectRequest) -> Vec<&'static str> {
    active_steps(request).into_iter().map(Step::name).collect()
}

pub struct LaravelPipeline<R: CommandRunner = SpawningCommands> {
    /// The process seam every step runs its commands through.
    pub runner: R,
    /// The resolved tooling the steps build their commands from.
    pub tooling: GenerationTooling,
    pub request: CreateLaravelProjectRequest,
    pub emitter: EventEmitter,
    pub service_ports: EnvServicePorts,
    /// Offset for step numbering to account for pre-pipeline steps (bun, service installs, starts).
    pub step_offset: u32,
    /// The project's resolved `local_url`, used as the authoritative `APP_URL`.
    pub app_url: String,
    /// Container mode with a service-backed database: the pod member that
    /// will serve it is not running during generation, and the native
    /// datastores must stay stopped, `php artisan migrate` would fail and
    /// roll the whole creation back. SQLite migrates without any service
    /// and is never skipped (review of PR #63).
    pub skip_service_migrations: bool,
    /// The native database service observed running at the port the `.env`
    /// points at, when the project's database is service-backed and the app
    /// runs in Native mode. `None` keeps the creation step inert: in
    /// Container mode the pod bootstraps the database from the `.env`
    /// (ADR 0016), and an unobserved service must never be acted on.
    pub native_database: Option<NativeDatabase>,
    /// The Bun version `packageManager` is pinned to, resolved by the caller
    /// when the request selects Bun: the pipeline never reaches the network.
    pub bun_version: Option<String>,
}

impl LaravelPipeline {
    /// Computes the pipeline step count without constructing a full pipeline.
    pub fn step_count(request: &CreateLaravelProjectRequest) -> u32 {
        active_steps(request).len() as u32
    }
}

impl<R: CommandRunner> LaravelPipeline<R> {
    /// Runs all pipeline steps. On failure, cleans up the project directory.
    pub async fn run(&self, parent_dir: &Path) -> Result<PathBuf> {
        self.request.validate()?;
        log::info!(
            "[Generation] Creating Laravel project '{}' (PHP {}, js_pm={:?}, scheduler={})",
            self.request.project_name,
            self.request.php_version,
            self.request.js_package_manager,
            self.request.task_scheduler,
        );
        let project_path = parent_dir.join(&self.request.project_name);

        run_steps(
            &project_path,
            &self.emitter,
            self.step_offset,
            active_steps(&self.request),
            Step::name,
            |step| self.run_step(step, parent_dir, &project_path),
        )
        .await?;
        Ok(project_path)
    }

    /// Executes a single step. This match is the only place the step→action
    /// mapping lives; order and activation come from [`STEP_ORDER`] / [`Step::is_active`].
    async fn run_step(&self, step: Step, parent_dir: &Path, project_path: &Path) -> Result<()> {
        match step {
            Step::CreatingProject => {
                scaffold::scaffold(
                    &self.runner,
                    &self.tooling,
                    &self.request,
                    parent_dir,
                    &self.emitter,
                )
                .await
            }
            Step::PostInstall => {
                post_install::post_install(
                    &self.runner,
                    &self.tooling,
                    &self.request,
                    project_path,
                    self.bun_version.as_deref(),
                    &self.emitter,
                )
                .await
            }
            Step::InstallingJsDeps => {
                js_deps::install_js_deps(
                    &self.runner,
                    &self.tooling,
                    &self.request,
                    project_path,
                    &self.emitter,
                )
                .await
            }
            Step::RunningKitHooks => {
                kit_hooks::run(&self.runner, &self.tooling, project_path, &self.emitter).await
            }
            Step::ConfiguringEnvironment => {
                env_config::configure_env(
                    &self.request,
                    &self.service_ports,
                    project_path,
                    &self.app_url,
                )
                .await?;
                vite::configure_https(
                    project_path,
                    &self.tooling.server_cert,
                    &self.tooling.server_key,
                )
                .await
            }
            Step::CreatingDatabase => {
                if let Some(target) = &self.native_database {
                    // The name matches the .env's DB_DATABASE by construction:
                    // both derive from the same app_url slug.
                    database::create_database(
                        &self.runner,
                        target,
                        &env_config::database_name(&self.app_url),
                        &self.emitter,
                    )
                    .await
                } else {
                    // Container mode, or the native service was not observed
                    // running: no gesture on a state the pipeline has not
                    // observed, the pod (ADR 0016) or the user handles it.
                    log::info!(
                        "[Projects] Database creation skipped: no running native database service"
                    );
                    Ok(())
                }
            }
            Step::RunningMigrations => {
                if self.skip_service_migrations {
                    // The database lives in the pod, started only by the
                    // birth gesture after this pipeline: migrations are
                    // deferred to the user once the pod runs (review of
                    // PR #63).
                    log::info!(
                        "[Projects] Migrations skipped: the database is the pod's, not running yet"
                    );
                    Ok(())
                } else {
                    migrations::run_migrations(
                        &self.runner,
                        &self.tooling,
                        project_path,
                        &self.emitter,
                    )
                    .await
                }
            }
            Step::ConfiguringTests => {
                testing::configure_testing(
                    &self.runner,
                    &self.tooling,
                    &self.request,
                    project_path,
                    &self.emitter,
                )
                .await
            }
            Step::InstallingPackages => {
                packages::install_packages(
                    &self.runner,
                    &self.tooling,
                    &self.request,
                    &self.service_ports,
                    project_path,
                    &self.app_url,
                    &self.emitter,
                )
                .await
            }
            Step::ConfiguringProxies => proxies::configure_trusted_proxies(project_path).await,
            Step::SyncingEnv => env_sync::sync_env_example(project_path).await,
            Step::InitializingGit => {
                super::super::delivery::laravel(
                    project_path,
                    &self.request,
                    self.bun_version.as_deref(),
                )?;
                git_init::git_init(project_path).await
            }
        }
    }
}
