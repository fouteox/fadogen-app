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
/// clear a Cleanup-owned one — a global sweep success resolves any cleanup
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
    /// Persists a failure in the startup reconciliation slot,
    /// Startup-owned: the recovery path of every failure with no caller —
    /// or no direct same-state retry — to surface it, read by the
    /// Container dashboard's same-mode retry (review of PR #63).
    pub async fn record_startup_reconciliation_error(&self, error: &crate::error::AppError) {
        *self.startup_reconciliation_error.write().await = ReconciliationError::startup(error);
    }

    /// Persists a half-committed PHP mutation failure in its OWN slot,
    /// independent of the startup reconciliation: mode switches, image
    /// retries and startup rollouts neither clear nor displace it, and it
    /// never displaces their failures either — both debts stay visible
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
    /// Only a definite NotFound suppresses the insertion — an indeterminate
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
    /// the mode-race debts a creation records (review of PR #63). The
    /// creation-debt scopes are also persisted on the project row, so a
    /// relaunch reconstructs them instead of forgetting the unprovisioned
    /// backend (review of PR #63).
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
        // whose repair no pod gesture provides — the next successful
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
        let mut entry = ProjectReconciliationError { scope, value };
        if matches!(
            scope,
            ProjectErrorScope::ContainerCreationDebt | ProjectErrorScope::NativeCreationDebt
        ) && let Err(e) = self
            .projects
            .service
            .set_creation_debt(project_id, Some(&entry))
            .await
        {
            // The failed persistence is not silently accepted: the debt
            // itself now warns that it will not survive a relaunch, so the
            // banner tells the user to act before the process dies with the
            // only remaining copy (review of PR #63).
            log::warn!("[Mode] Creation debt of {project_id} not persisted: {e}");
            let chained: crate::error::AppError =
                crate::domain::services::error::ServiceError::InitFailed(format!(
                    "{error}; this warning could not be persisted and will NOT survive an \
                     app relaunch: {e}"
                ))
                .into();
            if let Ok(chained_value) = serde_json::to_value(&chained) {
                entry.value = chained_value;
            }
        }
        errors.insert(project_id.to_string(), entry);
    }

    /// Clears a project's pending failure repaired by its own pod
    /// reconciliation: the gesture (or a full Container switch) that just
    /// completed redeposited and drove the pod, which also provides the
    /// backend a Container-creation debt was missing. A Native-creation
    /// debt survives — no pod carries its singletons; only a completed
    /// Native switch (or the project's deletion) clears it — and so do a
    /// deletion replay and a pending PHP repair, which only the deletion
    /// (or the repair) actually finishing resolves (review of PR #63).
    pub async fn clear_project_reconciliation_error(&self, project_id: &str) {
        let mut errors = self.project_reconciliation_errors.write().await;
        match errors.get(project_id) {
            Some(e)
                if matches!(
                    e.scope,
                    ProjectErrorScope::NativeCreationDebt
                        | ProjectErrorScope::DeletionReplay
                        | ProjectErrorScope::PhpRepair
                ) =>
            {
                return;
            }
            Some(e) => {
                // The in-memory entry only goes once the durable copy is
                // cleared: removed first, a failed clear would resurrect a
                // repaid debt at the next launch with nothing left to
                // retry it — kept, its message names the stale persisted
                // copy and the next successful gesture retries the clear
                // (review of PR #63).
                if e.scope == ProjectErrorScope::ContainerCreationDebt
                    && let Err(err) = self
                        .projects
                        .service
                        .set_creation_debt(project_id, None)
                        .await
                {
                    log::warn!("[Mode] Creation debt of {project_id} not cleared: {err}");
                    let chained: crate::error::AppError =
                        crate::domain::services::error::ServiceError::InitFailed(format!(
                            "the creation debt is repaid but its persisted copy could not be \
                             cleared and will reappear at the next launch: {err}"
                        ))
                        .into();
                    if let Ok(value) = serde_json::to_value(&chained) {
                        errors.insert(
                            project_id.to_string(),
                            ProjectReconciliationError {
                                scope: ProjectErrorScope::ContainerCreationDebt,
                                value,
                            },
                        );
                    }
                    return;
                }
            }
            None => {}
        }
        errors.remove(project_id);
    }

    /// Clears a project's pending failure only when it carries the given
    /// scope: the repair that owns that scope verifiably completed for
    /// this project — other owners' failures are unrelated and stay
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
    pub sync: Arc<RwLock<Option<SyncState>>>,
    pub initial_minimize_pending: AtomicBool,
    pub generating_project: AtomicBool,
    /// Serializes the mode orchestrations: a user switch and the deferred
    /// Container-mode startup (deposit + pod reconciliation) must never
    /// interleave — a startup restart landing after a switch to Native
    /// would bring a pod back up against the native services.
    pub mode_switch_lock: Arc<tokio::sync::Mutex<()>>,
    /// Generation counter of the image reconciliations: bumped whenever a
    /// switch's pre-pull succeeds (`images_ready`). The deferred startup
    /// pull, which runs outside the mode switch lock, records the
    /// generation before pulling and drops its own failure when a newer
    /// switch reconciled meanwhile — a superseded failure would report a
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
    /// id: one project's recovery signal must never displace — nor be
    /// cleared by — another's (review of PR #63). An entry is removed by a
    /// later successful gesture on ITS project, and the whole map by a
    /// completed Container switch, whose start gestures repair every
    /// switched-on pod.
    pub project_reconciliation_errors: Arc<RwLock<HashMap<String, ProjectReconciliationError>>>,
    /// A half-committed PHP default change or removal whose recovery
    /// stayed broken, in its own slot: independent of (and never displaced
    /// by) the startup reconciliation — see
    /// [`Self::record_php_mutation_reconciliation_error`].
    pub php_mutation_error: Arc<RwLock<Option<serde_json::Value>>>,
    /// Latest `mode:image-pull-progress` payload of every batch still
    /// running, keyed by batch identity and mirrored by the decorated
    /// emitter below: a pull can start before the frontend mounts its
    /// event listeners (Tauri events are not replayed), and the polled
    /// mode status lets it catch up. Keyed like the frontend store: an
    /// overlapping batch's completion must not hide the one still pulling.
    /// `parking_lot`: written from the synchronous emit path.
    pub image_pull_live:
        Arc<parking_lot::RwLock<std::collections::BTreeMap<u64, serde_json::Value>>>,
}

pub struct ProjectsState {
    pub service: projects::ProjectService,
    pub directory_watchers: Arc<RwLock<HashMap<String, WatcherHandle>>>,
    /// Native Octane watchers, keyed by project id: one per project with
    /// Octane enabled, switched on, in Container mode (ADR 0018). Dropping
    /// a handle stops its watcher; the application layer reconciles this
    /// map on every gesture that can change the three conditions.
    pub octane_watchers: Arc<RwLock<HashMap<String, OctaneWatcherHandle>>>,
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
            emitter,
            podman: PodmanCli::new(),
            projects: ProjectsState {
                service: projects::ProjectService::new(pool.clone()),
                directory_watchers: Arc::new(RwLock::new(HashMap::new())),
                octane_watchers: Arc::new(RwLock::new(HashMap::new())),
            },
            php: PhpState {
                service: php::PhpService::new(pool.clone(), running_fpm.clone()),
                running_fpm,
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
            sync: Arc::new(RwLock::new(None)),
            initial_minimize_pending: AtomicBool::new(false),
            generating_project: AtomicBool::new(false),
            mode_switch_lock: Arc::new(tokio::sync::Mutex::new(())),
            image_pull_generation: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            startup_reconciliation_error: Arc::new(RwLock::new(None)),
            project_reconciliation_errors: Arc::new(RwLock::new(HashMap::new())),
            php_mutation_error: Arc::new(RwLock::new(None)),
            image_pull_live,
        }
    }
}
