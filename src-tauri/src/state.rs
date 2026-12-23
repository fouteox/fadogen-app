use crate::domain::projects::generation::gate::GenerationGate;
use crate::domain::projects::{self, WatcherHandle};
use crate::domain::services::mode::octane::OctaneWatcherHandle;
use crate::domain::services::{caddy::CaddyServiceState, mailpit::RunningMailpit, php, vp};
use crate::domain::services::{
    cloudflared::RunningTunnel, datastore, singleton::RunningSingleton, singleton::ServiceMetadata,
    singleton::SingletonServiceState,
};
use crate::domain::teams::sync::state::SyncState;
use crate::infra::podman::PodmanCli;
use crate::shared::event_emitter::EventEmitter;
use php::RunningFpm;
use sqlx::SqlitePool;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;

/// Application state shared across commands.
///
/// Uses `tokio::sync::RwLock` for data accessed in async contexts,
/// and `parking_lot::RwLock` for log buffers accessed from synchronous logger threads.
/// Which path stored the pending reconciliation failure. Ownership is the
/// tag, never the payload: the watcher cleanup and the startup rollout can
/// store byte-identical errors, and a successful orphan sweep may only
/// clear a Cleanup-owned one, a global sweep success resolves any cleanup
/// failure, but says nothing about a pending startup rollout (review of
/// PR #63).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReconciliationErrorSource {
    /// The deferred startup reconciliation and its kin without a caller.
    Startup,
    /// The deleted-project orphan sweep run by the filesystem watcher.
    Cleanup,
}

/// A reconciliation failure pending display, tagged with its owner.
#[derive(Debug, Clone)]
pub struct ReconciliationError {
    pub source: ReconciliationErrorSource,
    pub value: serde_json::Value,
}

impl ReconciliationError {
    /// Serializes an error into a Startup-owned slot value.
    pub fn startup(error: &crate::error::AppError) -> Option<Self> {
        Some(Self {
            source: ReconciliationErrorSource::Startup,
            value: serde_json::to_value(error).ok()?,
        })
    }

    /// Serializes an error into a Cleanup-owned slot value.
    pub fn cleanup(error: &crate::error::AppError) -> Option<Self> {
        Some(Self {
            source: ReconciliationErrorSource::Cleanup,
            value: serde_json::to_value(error).ok()?,
        })
    }
}

pub use crate::domain::projects::model::{ProjectErrorScope, ProjectReconciliationError};
impl AppState {
    /// Runs the linger check of a host that runs the Engine itself and keeps
    /// its outcome for the mode status, each check replacing the one before.
    pub async fn refresh_linger_warning(&self) {
        *self.linger_warning.write().await =
            crate::domain::services::mode::linger::ensure(&self.podman).await;
    }

    /// Reads the system `network-online.target` of a host that runs the
    /// Engine itself and keeps the outcome for the mode status, each read
    /// replacing the one before.
    pub async fn refresh_network_online_warning(&self) {
        *self.network_online_warning.write().await =
            crate::domain::services::mode::network_online::check(&self.podman).await;
    }

    /// Reads the networking mode of a default Machine that may predate the
    /// app and keeps the outcome for the mode status, each read replacing
    /// the one before. Only a WSL Machine is ever inspected.
    pub async fn refresh_user_mode_networking_warning(&self) {
        *self.user_mode_networking_warning.write().await =
            crate::domain::services::mode::user_mode_networking::check(&self.podman).await;
    }

    /// Reads the transport of the Windows drives in a running WSL Machine
    /// and keeps the outcome for the mode status, each read replacing the
    /// one before. Nothing is read on a platform whose Machine is not WSL.
    pub async fn refresh_drive_transport_warning(&self) {
        *self.drive_transport_warning.write().await =
            crate::domain::services::mode::drive_transport::check(
                &self.podman,
                crate::domain::services::mode::Platform::current(),
            )
            .await;
    }

    /// Records whether the polled mode status sees the default Machine
    /// running, and reads the drive transport again each time it sees the
    /// Machine come up. The gesture the 9p warning leaves to the user,
    /// `wsl --shutdown` then `podman machine start`, restarts the Machine
    /// while the app runs, and the warning follows it rather than the read
    /// of the last launch or switch.
    pub async fn observe_machine_running(&self, running: bool) {
        if self.machine_came_up(running) {
            self.refresh_drive_transport_warning().await;
        }
    }

    /// Whether `running` is the first poll to see the Machine running since
    /// a poll saw it otherwise, or since the app started.
    pub(crate) fn machine_came_up(&self, running: bool) -> bool {
        let was_running = self
            .machine_seen_running
            .swap(running, std::sync::atomic::Ordering::Relaxed);
        running && !was_running
    }

    /// Persists a failure in the startup reconciliation slot,
    /// Startup-owned: the recovery path of every failure with no caller,
    /// or no direct same-state retry, to surface it, read by the
    /// Container dashboard's same-mode retry (review of PR #63).
    pub async fn record_startup_reconciliation_error(&self, error: &crate::error::AppError) {
        *self.startup_reconciliation_error.write().await = ReconciliationError::startup(error);
    }

    /// Persists a half-committed PHP mutation failure in its OWN slot,
    /// independent of the startup reconciliation: mode switches, image
    /// retries and startup rollouts neither clear nor displace it, and it
    /// never displaces their failures either, both debts stay visible
    /// until each recovery path completes (review of PR #63).
    pub async fn record_php_mutation_reconciliation_error(&self, error: &crate::error::AppError) {
        if let Ok(value) = serde_json::to_value(error) {
            *self.php_mutation_error.write().await = Some(value);
        }
    }

    /// Clears the PHP mutation slot: the full PHP repair (marker AND
    /// pinned rows) verifiably completed (review of PR #63).
    pub async fn clear_php_mutation_reconciliation_error(&self) {
        *self.php_mutation_error.write().await = None;
    }

    /// Records a per-project gesture failure, unless the row is CONFIRMED
    /// gone: a deletion completing while the gesture ran has already pruned
    /// this id, and re-inserting would strand a banner no retry can clear.
    /// Only a definite NotFound suppresses the insertion, an indeterminate
    /// read (a busy database) keeps the recovery signal, the row most
    /// likely still exists (review of PR #63).
    pub async fn record_project_reconciliation_error(
        &self,
        project_id: &str,
        error: &crate::error::AppError,
    ) {
        self.record_project_error_scoped(project_id, error, ProjectErrorScope::PodReconciliation)
            .await;
    }

    /// [`record_project_reconciliation_error`] with an explicit scope, for
    /// the failures whose repair no pod gesture provides (review of
    /// PR #63).
    pub async fn record_project_error_scoped(
        &self,
        project_id: &str,
        error: &crate::error::AppError,
        scope: ProjectErrorScope,
    ) {
        let Ok(value) = serde_json::to_value(error) else {
            return;
        };
        let mut errors = self.project_reconciliation_errors.write().await;
        if matches!(
            self.projects.service.get_project(project_id).await,
            Err(crate::domain::projects::error::ProjectError::NotFound(_))
        ) {
            return;
        }
        // A stronger pending debt is never downgraded: a later pod gesture
        // failing must not displace a creation debt or a deletion replay,
        // whose repair no pod gesture provides, the next successful
        // gesture would then clear the downgraded entry (review of
        // PR #63).
        if scope == ProjectErrorScope::PodReconciliation
            && matches!(
                errors.get(project_id),
                Some(e) if e.scope != ProjectErrorScope::PodReconciliation
            )
        {
            return;
        }
        let entry = ProjectReconciliationError { scope, value };
        errors.insert(project_id.to_string(), entry);
    }

    /// Clears a project's pending failure repaired by its own pod
    /// reconciliation: the gesture that just completed redeposited and
    /// drove the pod. A deletion replay and a pending PHP repair survive:
    /// only the deletion (or the repair) actually finishing resolves them
    /// (review of PR #63).
    pub async fn clear_project_reconciliation_error(&self, project_id: &str) {
        let mut errors = self.project_reconciliation_errors.write().await;
        if matches!(
            errors.get(project_id),
            Some(e) if matches!(
                e.scope,
                ProjectErrorScope::DeletionReplay | ProjectErrorScope::PhpRepair
            )
        ) {
            return;
        }
        errors.remove(project_id);
    }

    /// Clears a project's pending failure only when it carries the given
    /// scope: the repair that owns that scope verifiably completed for
    /// this project, other owners' failures are unrelated and stay
    /// (review of PR #63).
    pub async fn clear_project_error_scoped(&self, project_id: &str, scope: ProjectErrorScope) {
        let mut errors = self.project_reconciliation_errors.write().await;
        if matches!(errors.get(project_id), Some(e) if e.scope == scope) {
            errors.remove(project_id);
        }
    }
}

/// A run holding a server's provisioning slot.
pub struct ProvisioningRun {
    /// Shared with the runner, so that `cancel_provisioning` stops it.
    pub cancel: CancellationToken,
    /// Whether this run is a key rotation, which a later rotation never waits behind.
    pub rotation: bool,
    /// A rotation refused while this run held the slot, started once the run releases it.
    pub deferred: Option<Box<dyn FnOnce() + Send>>,
}

/// In-flight provisioning runs, keyed by server id.
pub type ProvisioningRuns = Arc<parking_lot::Mutex<HashMap<String, ProvisioningRun>>>;

pub struct AppState {
    pub db: SqlitePool,
    pub(crate) recovery: Arc<crate::domain::identity::recovery::PendingRecovery>,
    pub emitter: EventEmitter,
    /// The Podman boundary (the only way the app talks to the Engine).
    pub podman: PodmanCli,
    pub projects: ProjectsState,
    pub php: PhpState,
    pub vp: VpState,
    pub caddy: CaddyServiceState,
    pub mailpit: SingletonServiceState<RunningMailpit, ()>,
    pub reverb: SingletonServiceState<RunningSingleton, ServiceMetadata>,
    pub garage: SingletonServiceState<RunningSingleton, ServiceMetadata>,
    pub typesense: SingletonServiceState<RunningSingleton, ServiceMetadata>,
    pub datastore: DatastoreState,
    pub tunnels: Arc<RwLock<HashMap<String, RunningTunnel>>>,
    /// In-flight provisioning runs, keyed by server id.
    ///
    /// Guarded by a `parking_lot::Mutex`: it is only ever locked for the brief,
    /// synchronous check-insert-remove of a run registration (never across an
    /// `.await`), so a sync lock is the right tool and lets the RAII run guard
    /// free the slot on drop without spawning a task.
    pub provisioning: ProvisioningRuns,
    /// The rotations this launch already tried, which their own blob writes never
    /// start again.
    pub rotation_attempts:
        crate::domain::servers::provisioning::rotation_attempts::RotationAttempts,
    pub sync: Arc<RwLock<Option<SyncState>>>,
    /// The team received from an inviter, until the user confirms who sent it.
    pub(crate) join_offers: crate::domain::teams::invite::JoinOffers,
    pub initial_minimize_pending: AtomicBool,
    /// Arbitrates a project generation against the service changes that
    /// can stop a database under it.
    pub generation_gate: GenerationGate,
    /// Serializes the mode orchestrations: a user switch and the deferred
    /// Container-mode startup (deposit + pod reconciliation) must never
    /// interleave, a startup restart landing after a switch to Native
    /// would bring a pod back up against the native services.
    pub mode_switch_lock: Arc<tokio::sync::Mutex<()>>,
    /// Generation counter of the image reconciliations: bumped whenever a
    /// switch's pre-pull succeeds (`images_ready`). The deferred startup
    /// pull, which runs outside the mode switch lock, records the
    /// generation before pulling and drops its own failure when a newer
    /// switch reconciled meanwhile, a superseded failure would report a
    /// broken reconciliation the newer rollout just completed.
    pub image_pull_generation: Arc<std::sync::atomic::AtomicU64>,
    /// Failure of the deferred startup reconciliation (image pre-pull or
    /// the Unit rollout after it), serialized `AppError` for i18n like the
    /// service startup errors: that path has no caller to surface it to,
    /// and without it the dashboard would show the old containers as
    /// healthy with no hint that the release reconciliation is pending.
    /// Cleared once a later pre-pull succeeds.
    pub startup_reconciliation_error: Arc<RwLock<Option<ReconciliationError>>>,
    /// Pending failures of explicit per-project gestures, keyed by project
    /// id: one project's recovery signal must never displace, nor be
    /// cleared by, another's (review of PR #63). An entry is removed by a
    /// later successful gesture on ITS project, and the whole map by a
    /// completed Container switch, whose start gestures repair every
    /// switched-on pod.
    pub project_reconciliation_errors: Arc<RwLock<HashMap<String, ProjectReconciliationError>>>,
    /// A half-committed PHP default change or removal whose recovery
    /// stayed broken, in its own slot: independent of (and never displaced
    /// by) the startup reconciliation, see
    /// [`Self::record_php_mutation_reconciliation_error`].
    pub php_mutation_error: Arc<RwLock<Option<serde_json::Value>>>,
    /// The linger the app could not turn on, as the last check left it: the
    /// first project entering the Container mode and every launch that has
    /// a container project write it, the polled mode status reads it. Each
    /// host check owns its slot, so one never displaces another.
    pub linger_warning: Arc<RwLock<Option<crate::domain::services::mode::model::HostWarning>>>,
    /// The inactive `network-online.target` that delays every pod by 90 s,
    /// as the last read left it, written and read where
    /// [`Self::linger_warning`] is, in a slot of its own.
    pub network_online_warning:
        Arc<RwLock<Option<crate::domain::services::mode::model::HostWarning>>>,
    /// The default Machine found running without user-mode networking, as
    /// the last inspect left it, written and read where
    /// [`Self::linger_warning`] is, in a slot of its own.
    pub user_mode_networking_warning:
        Arc<RwLock<Option<crate::domain::services::mode::model::HostWarning>>>,
    /// The Windows drives found served over 9p, as the last read left it,
    /// read where [`Self::linger_warning`] is and written once the Machine
    /// runs, in a slot of its own.
    pub drive_transport_warning:
        Arc<RwLock<Option<crate::domain::services::mode::model::HostWarning>>>,
    /// Whether the last polled mode status saw the default Machine running,
    /// for [`Self::observe_machine_running`].
    pub machine_seen_running: Arc<std::sync::atomic::AtomicBool>,
    /// Latest `mode:image-pull-progress` payload of every batch still
    /// running, keyed by batch identity and mirrored by the decorated
    /// emitter below: a pull can start before the frontend mounts its
    /// event listeners (Tauri events are not replayed), and the polled
    /// mode status lets it catch up. Keyed like the frontend store: an
    /// overlapping batch's completion must not hide the one still pulling.
    /// `parking_lot`: written from the synchronous emit path.
    pub image_pull_live:
        Arc<parking_lot::RwLock<std::collections::BTreeMap<u64, serde_json::Value>>>,
    /// The startup files the shell integration left to the user, `None`
    /// until the startup setup has run, which the commands that read them
    /// wait for.
    pub shell_warnings: tokio::sync::watch::Sender<Option<Vec<crate::domain::shell::ShellWarning>>>,
    /// Whether the launch has settled the bundled binaries, which the PKI
    /// status waits for: under Linux it reads the bind capability of the
    /// Caddy binary, and a Caddy the launch replaces comes without it.
    pub bundled_settled: tokio::sync::watch::Sender<bool>,
}

pub struct ProjectsState {
    pub service: projects::ProjectService,
    pub directory_watchers: Arc<RwLock<HashMap<String, WatcherHandle>>>,
    /// Native Octane watchers, keyed by project id: one per project with
    /// Octane enabled, switched on, in Container mode (ADR 0018). Dropping
    /// a handle stops its watcher; the application layer reconciles this
    /// map on every gesture that can change the three conditions.
    pub octane_watchers: Arc<RwLock<HashMap<String, OctaneWatcherHandle>>>,
    /// The native Octane servers of the projects with Octane on in the
    /// Native mode (ADR 0028), keyed by project id.
    pub native_octane: php::native_octane::NativeOctaneServers,
    pub processes: crate::domain::projects::processes::Supervisor,
    /// What a gesture on one project waits at, before the mode switch lock.
    pub gates: projects::ProjectGates,
}

pub struct VpState {
    /// The watcher on vp's data directory, present while vp is installed:
    /// started at boot and after an install, dropped with `vp implode`.
    pub watcher: Arc<RwLock<Option<vp::watcher::VpWatcherHandle>>>,
}

impl VpState {
    /// Starts the watcher on vp's data directory unless one is already
    /// running or vp is not installed: the JavaScript page then follows
    /// installs done from a terminal or by a shim.
    pub async fn ensure_watcher(&self, emitter: EventEmitter) {
        let mut slot = self.watcher.write().await;
        if slot.is_none() {
            *slot = vp::watcher::start_env_watcher_for_installed_vp(emitter);
        }
    }
}

pub struct PhpState {
    pub service: php::PhpService,
    pub running_fpm: Arc<RwLock<HashMap<String, RunningFpm>>>,
    /// Shared by a gesture that makes a project native, from its plan to its
    /// mode write, and taken alone by the removal of a PHP version and by a
    /// change of a project's PHP version. The plan installs or checks the
    /// project's PHP line while the project is still a container project: a
    /// removal landing between the two would delete the line the project is
    /// about to be served by, and a version change would commit it native on
    /// a line the plan never installed.
    pub native_line_gate: Arc<RwLock<()>>,
}

pub struct DatastoreState {
    pub service: datastore::DatastoreService,
    pub running_services: Arc<RwLock<HashMap<String, datastore::RunningService>>>,
    pub service_logs: Arc<parking_lot::RwLock<HashMap<String, VecDeque<String>>>>,
    pub startup_errors: Arc<RwLock<HashMap<String, serde_json::Value>>>,
}

impl AppState {
    pub(crate) fn new(pool: SqlitePool, emitter: EventEmitter) -> Self {
        let running_fpm = Arc::new(RwLock::new(HashMap::new()));
        let running_services = Arc::new(RwLock::new(HashMap::new()));
        let service_logs = Arc::new(parking_lot::RwLock::new(HashMap::new()));

        // The emitter is decorated to mirror the image-pull events into
        // `image_pull_live`: whoever emits a pull (a switch, the deferred
        // startup), the polled mode status can replay the batches to a
        // frontend that mounted after the first event. Every active batch
        // is kept, keyed by identity: a completion only removes its own
        // entry, so an overlapping batch still pulling stays visible.
        let image_pull_live: Arc<
            parking_lot::RwLock<std::collections::BTreeMap<u64, serde_json::Value>>,
        > = Arc::new(parking_lot::RwLock::new(std::collections::BTreeMap::new()));
        let mirror = image_pull_live.clone();
        let inner = emitter;
        let emitter: EventEmitter = Arc::new(move |event: &str, payload: serde_json::Value| {
            use crate::shared::constants::events;
            if event == events::MODE_IMAGE_PULL_PROGRESS {
                if let Some(batch) = payload.get("batch").and_then(serde_json::Value::as_u64) {
                    mirror.write().insert(batch, payload.clone());
                }
            } else if event == events::MODE_IMAGE_PULL_COMPLETE
                && let Some(batch) = payload.get("batch").and_then(serde_json::Value::as_u64)
            {
                mirror.write().remove(&batch);
            }
            inner.emit(event, payload);
        });

        Self {
            db: pool.clone(),
            recovery: Arc::default(),
            emitter,
            podman: PodmanCli::for_os(crate::domain::services::mode::Platform::current().os),
            projects: ProjectsState {
                service: projects::ProjectService::new(pool.clone()),
                directory_watchers: Arc::new(RwLock::new(HashMap::new())),
                octane_watchers: Arc::new(RwLock::new(HashMap::new())),
                native_octane: Default::default(),
                processes: Default::default(),
                gates: Default::default(),
            },
            php: PhpState {
                service: php::PhpService::new(pool.clone(), running_fpm.clone()),
                running_fpm,
                native_line_gate: Arc::new(RwLock::new(())),
            },
            vp: VpState {
                watcher: Arc::new(RwLock::new(None)),
            },
            caddy: SingletonServiceState::new(),
            mailpit: SingletonServiceState::new(),
            reverb: SingletonServiceState::new(),
            garage: SingletonServiceState::new(),
            typesense: SingletonServiceState::new(),
            datastore: DatastoreState {
                service: datastore::DatastoreService::new(
                    pool,
                    running_services.clone(),
                    service_logs.clone(),
                ),
                running_services,
                service_logs,
                startup_errors: Arc::new(RwLock::new(HashMap::new())),
            },
            tunnels: Arc::new(RwLock::new(HashMap::new())),
            provisioning: Arc::new(parking_lot::Mutex::new(HashMap::new())),
            rotation_attempts: Default::default(),
            sync: Arc::new(RwLock::new(None)),
            join_offers: Default::default(),
            initial_minimize_pending: AtomicBool::new(false),
            generation_gate: GenerationGate::default(),
            mode_switch_lock: Arc::new(tokio::sync::Mutex::new(())),
            image_pull_generation: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            startup_reconciliation_error: Arc::new(RwLock::new(None)),
            project_reconciliation_errors: Arc::new(RwLock::new(HashMap::new())),
            php_mutation_error: Arc::new(RwLock::new(None)),
            linger_warning: Arc::new(RwLock::new(None)),
            network_online_warning: Arc::new(RwLock::new(None)),
            user_mode_networking_warning: Arc::new(RwLock::new(None)),
            drive_transport_warning: Arc::new(RwLock::new(None)),
            machine_seen_running: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            image_pull_live,
            shell_warnings: tokio::sync::watch::Sender::new(None),
            bundled_settled: tokio::sync::watch::Sender::new(false),
        }
    }
}
