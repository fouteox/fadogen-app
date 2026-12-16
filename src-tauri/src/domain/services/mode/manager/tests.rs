use std::sync::{Arc, Mutex};

use sqlx::sqlite::SqlitePoolOptions;

use super::*;
use crate::domain::services::mode::machine::MachineState;
use crate::infra::podman::fake::{PodmanCall, ScriptedPodman, command_failed, script_var};
use crate::infra::podman::{Channel, Machine};
use crate::shared::event_emitter::EventEmit;

const LINUX_X64: Platform = Platform {
    os: "linux",
    arch: "x86_64",
};

const WINDOWS_X64: Platform = Platform {
    os: "windows",
    arch: "x86_64",
};

fn running_default_machine() -> Vec<Machine> {
    vec![Machine {
        name: crate::infra::podman::DEFAULT_MACHINE_NAME.into(),
        running: true,
        starting: false,
    }]
}

/// Host-side Unit directories in a temp dir.
fn test_unit_paths() -> (tempfile::TempDir, UnitPaths) {
    let dir = tempfile::tempdir().expect("temp dir");
    let paths = UnitPaths {
        reference_dir: dir.path().join("units"),
        data_backup_dir: dir.path().join("data-backups"),
        php_settings_root: dir.path().join("php-settings"),
    };
    (dir, paths)
}

fn ok_ssh() -> crate::infra::podman::CommandOutput {
    crate::infra::podman::CommandOutput {
        code: Some(0),
        ..Default::default()
    }
}

/// `podman image exists` reporting the image absent.
fn absent_ssh() -> crate::infra::podman::CommandOutput {
    crate::infra::podman::CommandOutput {
        code: Some(1),
        ..Default::default()
    }
}

/// The single ssh call `redeposit_raw_file` sends: the batched deposit
/// script for one file (issue #58), `sh` with the script on stdin.
fn raw_deposit_call(file: &str, content: &str) -> PodmanCall {
    PodmanCall::Ssh {
        command: vec!["sh".to_string()],
        stdin: Some(
            units::deposit_script(Channel::Machine, &[(file, content)])
                .unwrap()
                .render(),
        ),
    }
}

fn recording_emitter() -> (EventEmitter, Arc<Mutex<Vec<String>>>) {
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    let emitter: EventEmitter = Arc::new(move |event: &str, _payload: serde_json::Value| {
        sink.lock().unwrap().push(event.to_string());
    });
    // Exercise the trait object path the domain uses.
    let _: &dyn EventEmit = emitter.as_ref();
    (emitter, events)
}

/// A migrated SQLite database in a temp dir, fresh at each call, for the
/// tests that replay a gesture over the same project name: `enter_on`
/// and `return_on` each open their own, and a loop opens one per turn.
async fn test_pool() -> (tempfile::TempDir, SqlitePool) {
    let dir = tempfile::tempdir().expect("temp dir");
    let url = format!(
        "sqlite:{}?mode=rwc",
        dir.path().join("fadogen.sqlite").display()
    );
    let pool = SqlitePoolOptions::new()
        .max_connections(2)
        .connect(&url)
        .await
        .expect("connect temp sqlite");
    sqlx::migrate!().run(&pool).await.expect("run migrations");
    (dir, pool)
}

/// A real directory for a test project: the resolution skips projects
/// whose tree is missing, so fictional paths would vanish from specs.
fn existing_project_path(name: &str) -> String {
    let dir = std::env::temp_dir().join("fadogen-mode-tests").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    dir.to_string_lossy().into_owned()
}
/// A project row, with a deterministic local URL derived from its name.
async fn create_project(
    pool: &SqlitePool,
    name: &str,
    php_version: &str,
) -> crate::domain::projects::Project {
    crate::domain::projects::repository::SqliteProjectRepository::new(pool.clone())
        .create(
            crate::domain::projects::model::CreateProjectRequest {
                name: name.to_string(),
                path: existing_project_path(name),
                watched_directory_id: None,
                mode: DevMode::Container,
                container_born_on: false,
                octane: false,
            },
            &format!("https://{name}.dev.localhost"),
            php_version,
        )
        .await
        .expect("create project")
}

/// Persists a container port for `id`, as a past switch would have.
async fn claim_port(pool: &SqlitePool, id: &str, port: u16) {
    assert!(
        crate::domain::projects::repository::SqliteProjectRepository::new(pool.clone())
            .try_claim_container_port(id, port)
            .await
            .expect("claim port")
    );
}

/// One step of a project switch as recorded by [`RecordingProjectSteps`].
#[derive(Debug, Clone, PartialEq, Eq)]
enum PStep {
    EnsureRuntime,
    Probe(String),
    StopTunnel,
    StopNativeOctane,
    StartNativeOctane,
    EnsureFpm(String),
    ApplyProxy,
    PurgePathCaches(std::path::PathBuf),
    VerifyServing(String),
}

/// Records the steps a project switch drives, and can make the write
/// probe fail.
#[derive(Default)]
struct RecordingProjectSteps<'a> {
    steps: Vec<PStep>,
    probe_failure: Option<ServiceError>,
    runtime_failure: Option<ServiceError>,
    /// The Podman calls already made when the proxy was reconciled: the
    /// gesture must carry the data before it changes what the Proxy
    /// local renders (ADR 0025), and only the call count can say so.
    podman: Option<&'a ScriptedPodman>,
    calls_before_the_proxy: Option<usize>,
    /// The Podman calls already made when the native Octane server was
    /// stopped or started: one server for one project (ADR 0028).
    calls_at_native_octane: Vec<usize>,
    /// What the platform answers about its native builds, all served
    /// when the test says nothing, and every question it was asked.
    native_builds: Option<NativeBuilds>,
    asked: Vec<super::super::native_plan::SharedUse>,
    /// A `.env` to rewrite while the first question is being answered,
    /// the lock released: what a developer saving the file does.
    env_saved_meanwhile: Option<(std::path::PathBuf, String)>,
    /// The project whose durable ON intent is read while the question
    /// is being answered, and what it read.
    intent_read_while_asked: Option<(&'a SqlitePool, String)>,
    born_on_while_asked: Option<bool>,
    /// Whether a newer explicit OFF gesture completes while the question
    /// is being answered, on the project `intent_read_while_asked` names.
    newer_off_while_asked: bool,
    /// What the purge answers, and the project whose mode it reads with
    /// the Podman calls already made: the purge must land before the
    /// arriving side serves the project, and only those two can say so.
    purge_failure: Option<ServiceError>,
    mode_read_at_purge: Option<(&'a SqlitePool, String)>,
    seen_at_purge: Option<(DevMode, Option<usize>)>,
    /// Whether the check that the started pod serves runs for real,
    /// against the scripted Podman, instead of answering Ok.
    verify_serving_for_real: bool,
}

impl ProjectSwitchSteps for RecordingProjectSteps<'_> {
    async fn verify_serving(
        &mut self,
        podman: &impl PodmanPort,
        pod: &crate::domain::services::mode::projects::ProjectPod,
    ) -> Result<()> {
        self.steps.push(PStep::VerifyServing(pod.slug.clone()));
        if self.verify_serving_for_real {
            super::super::serving::verify(podman, pod).await
        } else {
            Ok(())
        }
    }

    async fn native_builds(&mut self, asked: super::super::native_plan::SharedUse) -> NativeBuilds {
        self.asked.push(asked);
        if let Some((env, content)) = self.env_saved_meanwhile.take() {
            std::fs::write(env, content).unwrap();
        }
        if let Some((pool, project_id)) = &self.intent_read_while_asked {
            self.born_on_while_asked =
                Some(projects::birth_state(pool, project_id).await.unwrap().0);
            if self.newer_off_while_asked {
                projects::record_birth_state(pool, project_id, false)
                    .await
                    .unwrap();
            }
        }
        // Like the real read, a service nobody asked about is served.
        let platform = self.native_builds.unwrap_or_else(NativeBuilds::all_served);
        NativeBuilds {
            typesense: !asked.typesense || platform.typesense,
            garage: !asked.garage || platform.garage,
            ..platform
        }
    }

    async fn ensure_container_runtime(&mut self) -> Result<()> {
        self.steps.push(PStep::EnsureRuntime);
        match self.runtime_failure.take() {
            Some(failure) => Err(failure),
            None => Ok(()),
        }
    }

    async fn stop_project_tunnel(&mut self) {
        self.steps.push(PStep::StopTunnel);
    }

    async fn stop_native_octane(&mut self) {
        self.steps.push(PStep::StopNativeOctane);
        if let Some(podman) = self.podman {
            self.calls_at_native_octane.push(podman.calls().len());
        }
    }

    async fn start_native_octane(&mut self) -> Result<()> {
        self.steps.push(PStep::StartNativeOctane);
        if let Some(podman) = self.podman {
            self.calls_at_native_octane.push(podman.calls().len());
        }
        Ok(())
    }

    async fn ensure_project_fpm(&mut self, php_version: &str) -> Result<()> {
        self.steps.push(PStep::EnsureFpm(php_version.to_string()));
        Ok(())
    }

    async fn probe_project_write(
        &mut self,
        pod: &crate::domain::services::mode::projects::ProjectPod,
    ) -> Result<()> {
        self.steps.push(PStep::Probe(pod.slug.clone()));
        match self.probe_failure.take() {
            Some(failure) => Err(failure),
            None => Ok(()),
        }
    }

    async fn apply_project_proxy(&mut self) -> Result<()> {
        self.steps.push(PStep::ApplyProxy);
        self.calls_before_the_proxy = self.podman.map(|podman| podman.calls().len());
        Ok(())
    }

    async fn purge_path_caches(&mut self, project_root: &std::path::Path) -> Result<()> {
        self.steps
            .push(PStep::PurgePathCaches(project_root.to_path_buf()));
        if let Some((pool, project_id)) = &self.mode_read_at_purge {
            self.seen_at_purge = Some((
                project_mode(pool, project_id).await.unwrap(),
                self.podman.map(|podman| podman.calls().len()),
            ));
        }
        match self.purge_failure.take() {
            Some(failure) => Err(failure),
            None => Ok(()),
        }
    }
}

/// A Container-mode project storing on a local S3, in a tree of its
/// own so its `.env` reaches no other test.
async fn project_storing_on_s3(pool: &SqlitePool, name: &str) -> crate::domain::projects::Project {
    let path = std::env::temp_dir()
        .join("fadogen-mode-tests")
        .join(format!("{name}-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&path).unwrap();
    std::fs::write(
        path.join(".env"),
        format!(
            "AWS_ENDPOINT=http://127.0.0.1:3900\nAWS_BUCKET={name}\n\
             AWS_ACCESS_KEY_ID={}\n",
            crate::domain::services::garage::model::GARAGE_ACCESS_KEY_ID
        ),
    )
    .unwrap();
    crate::domain::projects::repository::SqliteProjectRepository::new(pool.clone())
        .create(
            crate::domain::projects::model::CreateProjectRequest {
                name: name.to_string(),
                path: path.to_string_lossy().into_owned(),
                watched_directory_id: None,
                mode: DevMode::Container,
                container_born_on: false,
                octane: false,
            },
            &format!("https://{name}.dev.localhost"),
            "8.4",
        )
        .await
        .expect("create project")
}

/// The purge failure a test hands the gesture.
fn purge_refused() -> ServiceError {
    ServiceError::PathCachesNotPurged {
        path: "bootstrap/cache/config.php".into(),
        detail: "Permission denied".into(),
    }
}

use copies::*;
use database::*;

mod activation;
mod birth;
mod cache;
mod concurrent_changes;
mod copies;
mod database;
mod deactivation;
mod degraded;
mod deposit;
mod import;
mod launch;
mod machine_host;
mod native;
mod platform;
mod preflight;
mod probe;
mod purge;
mod reconciliation;
mod retry;
mod rollback;
mod startup;
mod status;
mod tokens;
mod volumes;
