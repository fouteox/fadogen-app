use super::*;

/// A single Symfony pipeline step. Same one-source-of-truth pattern as the
/// Laravel `Step`: [`SYMFONY_STEP_ORDER`] + [`SymfonyStep::is_active`]
/// drive both the progress count and the executor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SymfonyStep {
    CreatingProject,
    ConfiguringEnvironment,
    CreatingDatabase,
    ConfiguringProxies,
    InitializingGit,
}

/// Canonical execution order of the Symfony steps. No migrations step:
/// `doctrine:migrations` stays the developer's gesture in both modes
/// (parity with ADR 0016), and no env sync: Symfony's convention commits
/// the `.env` itself.
const SYMFONY_STEP_ORDER: [SymfonyStep; 5] = [
    SymfonyStep::CreatingProject,
    SymfonyStep::ConfiguringEnvironment,
    SymfonyStep::CreatingDatabase,
    SymfonyStep::ConfiguringProxies,
    SymfonyStep::InitializingGit,
];

impl SymfonyStep {
    /// The i18n key emitted as the progress step identifier (all shared with
    /// the Laravel pipeline, so the frontend labels need no addition).
    fn name(self) -> &'static str {
        match self {
            SymfonyStep::CreatingProject => "creatingProject",
            SymfonyStep::ConfiguringEnvironment => "configuringEnvironment",
            SymfonyStep::CreatingDatabase => "creatingDatabase",
            SymfonyStep::ConfiguringProxies => "configuringProxies",
            SymfonyStep::InitializingGit => "initializingGit",
        }
    }

    /// Whether this step runs for the given request.
    fn is_active(self, request: &CreateSymfonyProjectRequest) -> bool {
        match self {
            SymfonyStep::CreatingDatabase => request.database != Database::Sqlite,
            _ => true,
        }
    }
}

fn active_steps(request: &CreateSymfonyProjectRequest) -> Vec<SymfonyStep> {
    SYMFONY_STEP_ORDER
        .into_iter()
        .filter(|step| step.is_active(request))
        .collect()
}

#[cfg(test)]
pub(super) fn compute_symfony_active_steps(
    request: &CreateSymfonyProjectRequest,
) -> Vec<&'static str> {
    active_steps(request)
        .into_iter()
        .map(SymfonyStep::name)
        .collect()
}

pub struct SymfonyPipeline<R: CommandRunner = SpawningCommands> {
    /// The process seam every step runs its commands through.
    pub runner: R,
    /// The resolved tooling the steps build their commands from.
    pub tooling: GenerationTooling,
    pub request: CreateSymfonyProjectRequest,
    pub emitter: EventEmitter,
    pub service_ports: EnvServicePorts,
    /// Offset for step numbering to account for pre-pipeline steps (service installs, starts).
    pub step_offset: u32,
    /// The project's resolved `local_url`; its hostname slug names the database.
    pub app_url: String,
    /// Same fail-closed contract as [`LaravelPipeline::native_database`]:
    /// `None` keeps the creation step inert, in Container mode the pod
    /// bootstraps the database from the `.env` (ADR 0016).
    pub native_database: Option<NativeDatabase>,
}

impl SymfonyPipeline {
    /// Computes the pipeline step count without constructing a full pipeline.
    pub fn step_count(request: &CreateSymfonyProjectRequest) -> u32 {
        active_steps(request).len() as u32
    }
}

impl<R: CommandRunner> SymfonyPipeline<R> {
    /// Runs all pipeline steps. On failure, cleans up the project directory.
    pub async fn run(&self, parent_dir: &Path) -> Result<PathBuf> {
        self.request.validate()?;
        log::info!(
            "[Generation] Creating Symfony project '{}' (PHP {}, type={:?})",
            self.request.project_name,
            self.request.php_version,
            self.request.project_type,
        );
        let project_path = parent_dir.join(&self.request.project_name);

        run_steps(
            &project_path,
            &self.emitter,
            self.step_offset,
            active_steps(&self.request),
            SymfonyStep::name,
            |step| self.run_step(step, parent_dir, &project_path),
        )
        .await?;
        Ok(project_path)
    }

    /// Executes a single step. This match is the only place the step→action
    /// mapping lives; order and activation come from [`SYMFONY_STEP_ORDER`] /
    /// [`SymfonyStep::is_active`].
    async fn run_step(
        &self,
        step: SymfonyStep,
        parent_dir: &Path,
        project_path: &Path,
    ) -> Result<()> {
        match step {
            SymfonyStep::CreatingProject => {
                scaffold::scaffold_symfony(
                    &self.runner,
                    &self.tooling,
                    &self.request,
                    parent_dir,
                    &self.emitter,
                )
                .await
            }
            SymfonyStep::ConfiguringEnvironment => {
                env_config::configure_symfony_env(
                    &self.request,
                    &self.service_ports,
                    project_path,
                    &self.app_url,
                )
                .await
            }
            SymfonyStep::CreatingDatabase => {
                if let Some(target) = &self.native_database {
                    // The name matches the DATABASE_URL's path by construction:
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
            SymfonyStep::ConfiguringProxies => {
                // Behind the Container reverse proxy the app receives plain
                // HTTP: without trusted proxies, HTTPS detection and URL
                // generation break, same reason as the Laravel step.
                proxies::configure_symfony_trusted_proxies(project_path).await
            }
            SymfonyStep::InitializingGit => {
                super::super::delivery::symfony(project_path, &self.request)?;
                git_init::git_init(project_path).await
            }
        }
    }
}
