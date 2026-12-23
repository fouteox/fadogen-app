//! Mode switching logic.

use sqlx::SqlitePool;

use crate::domain::projects::DevMode;
use crate::domain::services::error::{Result, ServiceError};
use crate::domain::units::catalog::CacheEngine;
use crate::domain::units::model::PathNaming;
use crate::domain::units::quadlet::Quadlet;
use crate::infra::podman::PodmanPort;
use crate::shared::event_emitter::EventEmitter;

use super::copy_due;
use super::copy_witness;
use super::data_copy::{self, CopyOccasion};
use super::engine::Platform;
use super::images;
use super::model::{ProjectSwitchSteps, UnitPaths};
use super::native_plan::{NativeBuilds, SharedUse};
use super::projects;
use super::schema_dump;
use super::units;

mod apply;
mod prepare;
mod reconcile;
mod stop;
mod transition;

/// What a per-project gesture asks of the project (ADR 0025). The three
/// states a project can be in are Native, Container switched off and
/// Container switched on, and this gesture is the only way between them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectTarget {
    /// Native: the pod is switched off, its deposited file and its volumes
    /// are kept, so coming back is a gesture that switches it on again, the
    /// mode is persisted, the PHP-FPM of the project's version is started if
    /// it is not running, and the Proxy local renders the project to it.
    Native,
    /// Container, with the pod's own interrupteur explicitly set (ADR 0017).
    Container(bool),
    /// Container, switched on, with the copy its members are still owed: the
    /// developer's answer to a copy that failed or was held, told that it
    /// replaces what the pod holds.
    ContainerWithItsData,
    /// The birth gesture of a project created in Container mode: switched
    /// on, and carrying the cache engine the creation form chose. The `.env`
    /// only ever says `redis`, and a newborn project has neither a native
    /// instance nor a deposited member, so this is the one gesture that can
    /// settle Valkey, the first deposit fixes it, and every later
    /// resolution reads it back off that copy, which outranks the native
    /// instance (ADR 0025).
    ///
    /// It carries the native builds the creation read as well: the creation
    /// already planned on them, installing no native Typesense or Garage
    /// the pod would carry, and a second read that got no answer would
    /// deposit a pod without the member the creation counted on.
    Born {
        cache: Option<CacheEngine>,
        native_builds: NativeBuilds,
    },
    /// Container, following the state the reference copy already records:
    /// the internal redeposit of a reconciliation (a PHP change, a shared
    /// service that moved its port), never a user gesture.
    ContainerRecorded,
}

impl ProjectTarget {
    /// The gesture a freshly created project owes its mode: a project
    /// created in Container mode is born switched on with the cache engine
    /// its form chose and the native builds its creation planned on, a
    /// native one owes nothing.
    pub fn at_birth(
        mode: DevMode,
        born_cache: Option<CacheEngine>,
        native_builds: NativeBuilds,
    ) -> Option<Self> {
        match mode {
            DevMode::Container => Some(Self::Born {
                cache: born_cache,
                native_builds,
            }),
            DevMode::Native => None,
        }
    }

    /// Whether this target leaves the project in the Container mode: what
    /// decides that the Engine and the Machine are made ready, and that the
    /// project's tunnel goes down.
    fn is_container(self) -> bool {
        self != Self::Native
    }

    /// The cache engine the project's birth carries, if this target is one.
    fn born_cache(self) -> Option<CacheEngine> {
        match self {
            Self::Born { cache, .. } => cache,
            _ => None,
        }
    }

    /// The native builds the project's creation read, if this target is its
    /// birth: the one answer both the creation and the first deposit follow.
    fn born_native_builds(self) -> Option<NativeBuilds> {
        match self {
            Self::Born { native_builds, .. } => Some(native_builds),
            _ => None,
        }
    }

    /// Whether this target may ask the platform which native builds it
    /// serves, a question the network answers: the developer's own gesture
    /// that switches a pod on. A birth brings the answer its creation
    /// already got. The internal redeposits run in loops over
    /// every project, a port that moved or a default PHP version that
    /// changed, and must not queue a probe per project behind an offline
    /// host; a pod switched off gains no member it would not start.
    fn asks_the_platform(self) -> bool {
        matches!(self, Self::Container(true) | Self::ContainerWithItsData)
    }

    /// Whether this target is the birth of a project created in Container
    /// mode, whose tree the generation built on the host.
    fn is_birth(self) -> bool {
        matches!(self, Self::Born { .. })
    }

    /// Whether this target IS the developer's decision, as opposed to the
    /// internal redeposit of a reconciliation: only an explicit one records
    /// a durable birth intent and commits a mode.
    fn is_explicit(self) -> bool {
        self != Self::ContainerRecorded
    }
}

/// Outcome of a per-project switch gesture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectSwitch {
    /// The gesture ran: deposits, service gesture and proxy reconciliation.
    Applied,
    /// A [`ProjectTarget::ContainerRecorded`] reconciliation found the
    /// project Native (read under the mode switch lock): nothing was
    /// touched. A native project has no pod to redeposit, and treating the
    /// refusal as data keeps the decision and the gesture atomic under one
    /// lock acquisition (review of PR #63).
    NotInContainerMode,
    /// A [`ProjectTarget::ContainerRecorded`] reconciliation found no
    /// reference copy recorded for the project: nothing runs for it,
    /// nothing to reconcile.
    NotDeposited,
}

/// The shared handles every per-project gesture drives: grouped so the
/// orchestration travels as one value instead of a parameter list Clippy
/// would rightly refuse.
pub struct ModeHandles<'a, P: PodmanPort> {
    pub podman: &'a P,
    pub unit_paths: &'a UnitPaths,
    pub pool: &'a SqlitePool,
    pub emitter: &'a EventEmitter,
    pub mode_switch_lock: &'a tokio::sync::Mutex<()>,
    /// The platform the gesture runs on: where a copy reaches the host
    /// loopback from its member.
    pub platform: Platform,
}

/// The mode persisted on a project's row, read under the mode switch lock.
async fn project_mode(pool: &SqlitePool, project_id: &str) -> Result<DevMode> {
    Ok(projects::load_project(pool, project_id).await?.mode)
}

/// Switches one project between the three states of ADR 0025: Native,
/// Container switched off, Container switched on. The desired state of the
/// pod IS the `[Install]` section of its deposited file (ADR 0017), so every
/// gesture is a redeposit:
///
/// - To Container: the Engine and the Machine are made ready on demand
///   (`ensure_container_runtime`), the pod's pinned images are pre-pulled
///   with progress (ADR 0015), a real write is probed through the shared
///   mount (ADR 0014), the caches the host compiled with absolute paths are
///   purged where the Machine names the tree otherwise (ADR 0014), the mode
///   is persisted, the project's tunnel stops
///   (its Caddyfile is built for PHP-FPM only), and the pod is redeposited
///   with or without `[Install]` and started or stopped.
/// - To Native: the pod is switched off, redeposited without `[Install]`,
///   then stopped, its file and its volumes kept, the caches the pod
///   compiled purged where the Machine names the tree otherwise, and only
///   THEN is the mode persisted, the PHP-FPM of the project's version
///   started if it is not running, and the Proxy local pointed at it. The Machine is never created
///   nor booted for this direction: a stop that cannot land leaves the
///   project a container project, reverted to its recorded ON state, which is
///   what the launch reconciliation still reaches, a native row with a
///   running pod would be reachable by nothing.
///
/// Nothing stops for another project: the two modes run side by side, and a
/// refused gesture refuses that project alone (ADR 0025).
///
/// The mutations run under `mode_switch_lock`, but the lock is never held
/// across the unbounded registry pull, another project's gesture must not
/// stay queued behind a slow download. The project's Caddyfile is
/// re-reconciled from its settled mode and desired state either way, and a
/// failure past the deposit completes the gesture before surfacing.
pub async fn switch_project(
    handles: &ModeHandles<'_, impl PodmanPort>,
    project_id: &str,
    target: ProjectTarget,
    steps: &mut impl ProjectSwitchSteps,
) -> Result<ProjectSwitch> {
    prepare::run(handles, project_id, target, steps).await
}

#[cfg(test)]
mod tests;
