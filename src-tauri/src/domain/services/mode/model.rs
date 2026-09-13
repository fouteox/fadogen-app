//! Mode models.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use serde::Serialize;
use tokio::sync::RwLock;

use crate::domain::services::cloudflared::RunningTunnel;
use crate::domain::services::datastore::RunningService;
use crate::domain::services::error::Result;
use crate::domain::services::mailpit::RunningMailpit;
use crate::domain::services::mode::engine::PodmanStatus;
use crate::domain::services::mode::machine::MachineState;
use crate::domain::services::mode::projects::ProjectPod;
use crate::domain::services::mode::units::UnitStatus;
use crate::domain::services::php::RunningFpm;
use crate::domain::services::singleton::RunningSingleton;
use crate::domain::settings::DevMode;

/// Complete status information for the frontend.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ModeStatus {
    /// Current development mode.
    pub current_mode: DevMode,
    /// State of the Engine and whether it makes the Container mode available.
    pub podman: PodmanStatus,
    /// State of the default Machine, `None` when it could not be observed
    /// (Engine unavailable, or the list itself failed).
    pub machine: Option<MachineState>,
    /// State of Fadogen's Units, observed only in Container mode on a running
    /// Machine, `None` otherwise.
    pub units: Option<Vec<UnitStatus>>,
    /// Whether the Proxy local is running.
    pub caddy_running: bool,
    /// Failure of the deferred startup reconciliation — the image pre-pull
    /// or the Unit rollout that follows it — filled by the application
    /// layer from its state (the domain observer knows nothing about it):
    /// that path has no caller to surface it to, and the dashboard must
    /// say the release reconciliation is still pending. Serialized
    /// `AppError` for i18n, like the service startup errors.
    #[specta(type = Option<crate::error::AppError>)]
    pub startup_reconciliation_error: Option<serde_json::Value>,
    /// The pinned image currently being pre-pulled, mirrored from the live
    /// events into the application state: a pull can start before the
    /// frontend mounts its event listeners (Tauri events are not
    /// replayed), and the polled status lets it catch up.
    #[specta(type = Option<crate::shared::events::ImagePullProgress>)]
    pub image_pull_progress: Option<serde_json::Value>,
}

/// Host-side directories the Unit deposit needs: where the Mailpit data
/// lives (mounted into the container so both modes share one mail history)
/// and where the reference copies of the deposited Units are kept.
pub struct UnitPaths {
    pub mailpit_data_dir: PathBuf,
    pub reference_dir: PathBuf,
    /// Root of the per-version native PHP settings (`infra::paths::
    /// php_settings_root`): the pod resolution derives the containers'
    /// `PHP_*` variables from the php.ini found there (issue #56).
    pub php_settings_root: PathBuf,
}

/// Runtime handles of every native service the Container mode stops. The
/// Proxy local is deliberately absent: it keeps running in both modes.
pub struct NativeStopHandles {
    pub php_fpm: Arc<RwLock<HashMap<String, RunningFpm>>>,
    pub datastore: Arc<RwLock<HashMap<String, RunningService>>>,
    pub mailpit: Arc<RwLock<Option<RunningMailpit>>>,
    pub reverb: Arc<RwLock<Option<RunningSingleton>>>,
    pub garage: Arc<RwLock<Option<RunningSingleton>>>,
    pub typesense: Arc<RwLock<Option<RunningSingleton>>>,
    /// Local tunnels serve their projects through PHP-FPM, which the
    /// Container mode stops, so they are torn down with the natives (their
    /// Caddyfiles are removed with them).
    pub tunnels: Arc<RwLock<HashMap<String, RunningTunnel>>>,
}

/// The side effects a mode switch drives on the local stack, behind a seam so
/// the switch sequence can be tested against the scripted Podman without
/// real processes. The application layer implements it on its state.
pub trait ModeSwitchSteps {
    /// Records a scoped database reconciliation failure independently of
    /// the bulk switch's first-error accumulator.
    async fn database_reconciliation_failed(
        &mut self,
        _project_id: &str,
        _failure: &crate::domain::services::error::ServiceError,
    ) {
    }

    /// Stops every native service except the Proxy local and waits for the
    /// Mailpit ports to be released.
    async fn stop_native_services(&mut self);

    /// Records that every pinned image the switch is about to run is
    /// present in the Machine: the pre-pull succeeded, or had nothing to
    /// fetch. The application layer clears its startup pre-pull error here
    /// rather than on the switch's `Ok` — a completed switch may still
    /// surface a post-pull failure (a broken Unit, the proxy) as an `Err`
    /// even though every image landed.
    async fn images_ready(&mut self);

    /// Probes that a container can really write through the shared mount at
    /// each project's path (ADR 0014), in one grouped `podman run` with a
    /// per-project fallback for attribution (issue #58); a failure refuses
    /// the switch to the Container mode.
    async fn probe_project_writes(&mut self, pods: &[&ProjectPod]) -> Result<()>;

    /// Regenerates the main Caddyfile for `mode` and applies it to the Proxy
    /// local: reloaded when running, started otherwise.
    async fn apply_local_proxy(&mut self, mode: DevMode) -> Result<()>;

    /// Starts the native services back (the Proxy local included when it is
    /// not running).
    async fn start_native_services(&mut self);
}

/// The side effects a per-project switch drives outside the Machine, behind
/// a seam so the gesture sequence can be tested against the scripted Podman.
/// The application layer implements it on its state.
pub trait ProjectSwitchSteps {
    /// Probes that a container can really write through the shared mount at
    /// the project's path (ADR 0014); a failure refuses the gesture.
    async fn probe_project_write(&mut self, pod: &ProjectPod) -> Result<()>;

    /// Re-reconciles the project's Caddyfile from the deposited desired
    /// state and reloads the Proxy local: a switched-off project falls back
    /// to the 404 page instead of proxying into the void.
    async fn apply_project_proxy(&mut self) -> Result<()>;

    /// The gesture's ghost guard ran the GLOBAL orphan sweep and it
    /// succeeded: every pending tombstone was consumed, so a stale
    /// Cleanup-owned reconciliation error is resolved — the application
    /// layer clears it here, or the dashboard would keep reporting a
    /// cleanup that already completed (review of PR #63).
    async fn orphan_sweep_completed(&mut self) {}
}
