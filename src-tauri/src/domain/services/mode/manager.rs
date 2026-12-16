//! Mode switching logic.

use sqlx::SqlitePool;
use tokio::sync::RwLock;

use crate::domain::projects::DevMode;
use crate::domain::services::caddy::RunningCaddy;
use crate::domain::services::error::{Result, ServiceError};
use crate::domain::units::catalog::CacheEngine;
use crate::domain::units::model::PathNaming;
use crate::domain::units::quadlet::Quadlet;
use crate::infra::podman::{Channel, PodmanPort};
use crate::shared::event_emitter::EventEmitter;

use super::copy_due;
use super::copy_witness;
use super::data_copy;
use super::engine::{self, Platform};
use super::images;
use super::machine::{self, HostState};
use super::model::{ModeStatus, ProjectSwitchSteps, UnitPaths};
use super::native_plan::{NativeBuilds, SharedUse};
use super::projects;
use super::schema_dump;
use super::units;

/// Gets the complete mode status for the frontend.
pub async fn get_mode_status(
    podman: &impl PodmanPort,
    platform: Platform,
    unit_paths: Option<&UnitPaths>,
    caddy_running: &RwLock<Option<RunningCaddy>>,
    pool: &SqlitePool,
) -> Result<ModeStatus> {
    // The gate every Machine-facing observation hangs on, now that no
    // global mode exists (ADR 0025). An unreadable listing reads as "no
    // container project": the Engine, Machine and Caddy states below do not
    // depend on it, and probing the Machine on a guess would cost an ssh
    // round trip for an app that may own no pod at all.
    let has_container_projects =
        match crate::domain::projects::repository::SqliteProjectRepository::new(pool.clone())
            .has_container_projects()
            .await
        {
            Ok(any) => any,
            Err(e) => {
                log::warn!("[Mode] Container projects not listed, none assumed: {e}");
                false
            }
        };
    let caddy_running = caddy_running.read().await.is_some();

    let podman_status = engine::detect(podman, platform).await;
    // The host is only worth observing when the Engine makes the Container
    // mode available; a failed observation degrades to "unknown", it does not
    // fail the whole status. A host without a Machine is read off the
    // channel alone, with no command at all.
    let host = if podman_status.unavailable_reason.is_none() {
        match machine::observe_host(podman).await {
            Ok(host) => Some(host),
            Err(e) => {
                log::warn!("[Mode] Machine observation failed: {e}");
                None
            }
        }
    } else {
        None
    };

    // The Units only run for a container project on a ready host, a running
    // Machine or a host that needs none; anywhere else the probe would only
    // add noise and latency.
    // Unresolvable host paths (`None`) degrade the same way: the rest of the
    // status does not depend on them. Unreadable reference copies degrade to
    // the static catalog: the project pods vanish from the panel, the rest
    // stays.
    let units = match unit_paths {
        Some(paths) if has_container_projects && host.is_some_and(HostState::ready) => {
            let observed = observable_units(paths, podman.channel()).unwrap_or_else(|e| {
                log::warn!(
                    "[Mode] Deposited project Units unreadable, observing the catalog alone: {e}"
                );
                units::catalog_observables(podman.channel())
            });
            match units::observe_units(podman, &observed).await {
                Ok(list) => Some(list),
                Err(e) => {
                    log::warn!("[Mode] Unit observation failed: {e}");
                    None
                }
            }
        }
        _ => None,
    };

    Ok(ModeStatus {
        has_container_projects,
        podman: podman_status,
        has_machine: podman.channel() == Channel::Machine,
        machine: host.and_then(HostState::machine),
        host_warnings: Vec::new(),
        units,
        caddy_running,
        startup_reconciliation_error: None,
        image_pull_progress: None,
    })
}

/// Every service an observation panel shows and whose journal is readable:
/// the static catalog, which belongs to no project, then each project's pod
/// and members, carrying that project's identity. One list feeds the
/// dashboard, every project's panel and the log allowlist, so a Unit is
/// shown exactly where it belongs and its journal is reachable exactly when
/// it is observed.
///
/// Each entry carries whether it is MEANT to run, always for the catalog
/// and the `[Install]` presence of the deposited pod file for a project, so
/// a deliberately switched-off pod is painted as normal instead of failed
/// (review of PR #63). See [`projects::deposited_project_units`] for how
/// the reference copies alone answer all of this.
pub fn observable_units(
    unit_paths: &UnitPaths,
    channel: Channel,
) -> Result<Vec<units::ObservableUnit>> {
    let mut observable = units::catalog_observables(channel);
    observable.extend(projects::deposited_project_units(
        &unit_paths.reference_dir,
    )?);
    Ok(observable)
}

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
        self == Self::Container(true)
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
    Ok(
        crate::domain::projects::repository::SqliteProjectRepository::new(pool.clone())
            .get_by_id(project_id)
            .await
            .map_err(|e| ServiceError::InvalidInput(e.to_string()))?
            .mode,
    )
}

/// Arbitrates a failure that struck while the gesture held NO lock (an
/// image pull, a write probe): the lock is reacquired and the same decisions
/// the locked path makes apply, a newer gesture supersedes this one (its
/// failure must not recreate a project error the newer success resolved), a
/// reconciliation finds the project gone Native, and only otherwise does the
/// original failure surface (review of PR #63).
///
/// No birth flag is rolled back here, unlike the global-mode era: a gesture
/// that fails before its mode write leaves the project in its previous mode,
/// and the bulk resolution only ever births a pod for a CONTAINER project,
/// a stale intent on a native row drives nothing (ADR 0025).
async fn arbitrate_unlocked_failure(
    pool: &SqlitePool,
    mode_switch_lock: &tokio::sync::Mutex<()>,
    project_id: &str,
    target: ProjectTarget,
    birth_write: &Option<projects::BirthWrite>,
    failure: ServiceError,
) -> Result<ProjectSwitch> {
    let _guard = mode_switch_lock.lock().await;
    if let Some(write) = birth_write
        && projects::birth_state(pool, project_id).await?.1 != write.revision
    {
        return Err(ServiceError::GestureSuperseded);
    }
    // Only the internal reconciliation yields to a completed Native
    // gesture: an explicit Container target IS the mode decision, and the
    // revision check above already caught a newer explicit gesture.
    if !target.is_explicit() {
        match project_mode(pool, project_id).await {
            Ok(DevMode::Native) => return Ok(ProjectSwitch::NotInContainerMode),
            Ok(DevMode::Container) => {}
            // The mode itself is unknowable: the original failure is the
            // story.
            Err(_) => return Err(failure),
        }
    }
    Err(failure)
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
    let &ModeHandles {
        podman,
        unit_paths,
        pool,
        emitter,
        mode_switch_lock,
        ..
    } = handles;
    // The spec is always resolved UNDER the lock, but the pull of a missing
    // image and the write probe run outside it, a Native switch gesture
    // must not stay queued behind a slow registry. Both can take a while,
    // so the resolution is redone every time the lock is re-acquired: a PHP
    // version or .env change landing meanwhile must not be overwritten by a
    // stale spec, a project deleted meanwhile refuses the gesture instead
    // of resurrecting its freshly removed Units, and the probe only ever
    // bind-mounts a path that was just re-validated, its mount would
    // resurrect a directory deleted during the pull (review of PR #63).
    // When the fresh spec needs other images, the gesture releases the lock
    // and pulls again; a spec that keeps moving gives up after a few
    // rounds. A `ContainerRecorded` target follows the state the reference
    // copy records, re-read under the lock each round: the PHP-update
    // reconciliation must not resurrect a pod an overlapping explicit OFF
    // just stopped (review of PR #63).
    // Whether the platform serves a native Typesense and Garage decides
    // whether the pod carries them as members (ADR 0025). Asked only by the
    // developer's own gesture that switches a pod on, and only about a
    // service the project uses with no member decided yet: a deposited
    // member stays whatever the answer. `asked` is what the answer in hand
    // covers, so the loop below asks again for a service it does not.
    let mut asked = SharedUse::default();
    let mut revision_before_the_probe: Option<i64> = None;
    let mut native_builds = match target.born_native_builds() {
        Some(read_at_creation) => {
            // Made durable first, see `ask_the_platform` below: a birth is
            // handed its answer instead of asking for it.
            projects::mark_owed_members(
                pool,
                &unit_paths.reference_dir,
                project_id,
                read_at_creation,
            )
            .await?;
            read_at_creation
        }
        None => NativeBuilds::all_served(),
    };
    let mut ensured_images: Option<Vec<String>> = None;
    let mut probed_images: Option<Vec<String>> = None;
    let mut birth_write: Option<projects::BirthWrite> = None;
    // The Engine and the Machine are made ready once per gesture, under the
    // lock: two projects entering the Container mode at the same time must
    // not both create the Machine (ADR 0025).
    let mut runtime_ready = false;
    let mut rounds = 0;
    let (pod, _mode_guard) = loop {
        rounds += 1;
        if rounds > 5 {
            // Exhaustion strikes with no lock held, exactly like a pull or
            // probe failure: the same arbitration decides whether a newer
            // gesture owns the outcome, so this error cannot displace its
            // success (review of PR #63).
            return arbitrate_unlocked_failure(
                pool,
                mode_switch_lock,
                project_id,
                target,
                &birth_write,
                ServiceError::InvalidInput(format!(
                    "project {project_id} kept changing while its images were being pulled; retry"
                )),
            )
            .await;
        }
        let guard = mode_switch_lock.lock().await;
        // Only the internal reconciliation yields to the project's mode: an
        // explicit target IS the mode decision, and a newer explicit gesture
        // is caught by the birth revision below. A reconciliation of a
        // project that went Native meanwhile has no pod to redeposit, and
        // must not undo the stop that native gesture just ran.
        if !target.is_explicit() && project_mode(pool, project_id).await? == DevMode::Native {
            return Ok(ProjectSwitch::NotInContainerMode);
        }
        let enabled = match target {
            // Native switches the pod off: its file and its volumes stay,
            // so coming back is a gesture that switches it on (ADR 0025).
            ProjectTarget::Native => false,
            ProjectTarget::Container(explicit) => explicit,
            // A project created in Container mode is born switched on.
            ProjectTarget::Born { .. } => true,
            ProjectTarget::ContainerRecorded => {
                match projects::recorded_state(pool, project_id, &unit_paths.reference_dir).await? {
                    Some(recorded) => {
                        // Arbitrated against the durable birth flag exactly
                        // like the bulk resolution: a copy the repair
                        // re-pinned to the pre-gesture state must not make
                        // this internal reconciliation resurrect it over
                        // the latest toggle intent (review of PR #63).
                        let (flag, revision) = projects::birth_state(pool, project_id).await?;
                        projects::arbitrate_desired(recorded, flag, revision)
                    }
                    // Never deposited: nothing runs for this project, nothing
                    // to reconcile.
                    None => return Ok(ProjectSwitch::NotDeposited),
                }
            }
        };
        // The question is put under the lock, against the `.env` the
        // resolution below is about to read, and answered with the lock
        // released, the answer coming from the network. A `.env` that
        // starts using another shared service while a probe runs is asked
        // about on the next round, never deposited under an answer that
        // did not cover it.
        //
        // Before the birth flag below, not after it: the flag outlives the
        // process, and a launch that found the ON intent without the token
        // this answer writes would start the pod without its member.
        if target.asks_the_platform() {
            // A newer explicit gesture that completed while the last probe
            // ran owns the outcome: this one had recorded no revision of
            // its own yet for the check below to compare, and resuming
            // would undo the newer decision.
            if let Some(revision) = revision_before_the_probe.take()
                && projects::birth_state(pool, project_id).await?.1 != revision
            {
                return Err(ServiceError::GestureSuperseded);
            }
            // A question that cannot be put refuses the gesture, nothing
            // having moved yet: the same read succeeding a moment later, at
            // the resolution, would deposit the pod under "all served"
            // without the member it needs.
            let current =
                projects::undeposited_shared_use(pool, &unit_paths.reference_dir, project_id)
                    .await?;
            // Nothing to ask when the answer in hand covers the `.env` as
            // it stands.
            if (current.typesense && !asked.typesense) || (current.garage && !asked.garage) {
                revision_before_the_probe = Some(projects::birth_state(pool, project_id).await?.1);
                drop(guard);
                asked = SharedUse {
                    typesense: asked.typesense || current.typesense,
                    garage: asked.garage || current.garage,
                };
                native_builds = steps.native_builds(asked).await;
                // The members that answer owes the pod are made durable before
                // any mode is written: a gesture that fails before the member's
                // copy lands is retried by the launch pass, which asks nothing
                // and would deposit the pod without it for good. A token that
                // cannot be written refuses the gesture, through the same
                // arbitration as any failure that strikes with no lock held.
                if let Err(failure) = projects::mark_owed_members(
                    pool,
                    &unit_paths.reference_dir,
                    project_id,
                    native_builds,
                )
                .await
                {
                    return arbitrate_unlocked_failure(
                        pool,
                        mode_switch_lock,
                        project_id,
                        target,
                        &birth_write,
                        failure,
                    )
                    .await;
                }
                continue;
            }
        }
        // An explicit gesture IS the desired-state decision (ADR 0017):
        // made durable in the row's birth flag FIRST, under the lock,
        // before any resolution or remote mutation, a gesture failing
        // anywhere past this point (a birth gesture failing before any
        // copy lands included) leaves the bulk resolution birthing the
        // copy-less project exactly as the user asked, never from a stale
        // creation-time snapshot; a failure here refuses the gesture
        // before anything moved (review of PR #63).
        if target.is_explicit() {
            match &birth_write {
                None => {
                    birth_write =
                        Some(projects::record_birth_state(pool, project_id, enabled).await?);
                }
                Some(write) => {
                    // The birth revision IS the gesture revision: this
                    // gesture's write bumped it before releasing the lock,
                    // and finding another revision now means a NEWER
                    // explicit gesture completed in between, even one
                    // that wrote the same boolean. This stale intent must
                    // not undo it (review of PR #63).
                    if projects::birth_state(pool, project_id).await?.1 != write.revision {
                        return Err(ServiceError::GestureSuperseded);
                    }
                }
            }
        }
        // The Engine and the default Machine are made ready on demand, by
        // the first project that needs them (ADR 0025): a refusal here
        // leaves the project running exactly as it did. The Native
        // direction never gets here, it must not create, nor boot, a
        // Machine to switch a project away from it.
        if target.is_container() && !runtime_ready {
            steps.ensure_container_runtime().await?;
            runtime_ready = true;
        }
        // A spec that cannot resolve, a missing tree, an unreadable .env,
        // a PHP version without image, must never pin a running pod ON:
        // off falls back to the deposited identity alone, while on keeps
        // refusing with the resolution's own error (review of PR #63).
        let pod = match projects::resolve_project_pod(
            pool,
            &unit_paths.php_settings_root,
            &unit_paths.reference_dir,
            project_id,
            enabled,
            target.born_cache(),
            native_builds,
        )
        .await
        {
            Ok(pod) => pod,
            Err(failure) if !enabled => {
                log::warn!(
                    "[Mode] Project {project_id} cannot be resolved ({failure}); switching off \
                     from the deposited identity"
                );
                let slug = projects::project_slug(pool, project_id).await?;
                let mut first_failure: Option<ServiceError> = None;
                match switch_off_deposited_pod(podman, unit_paths, &slug).await {
                    Ok(true) => {}
                    Ok(false) => {
                        // No reference copy is NOT proof that nothing was
                        // deposited: a first ON deposit can have landed
                        // remote Quadlets and lost the Machine before any
                        // copy, its immediate repair failing with it. The
                        // identity-derived removal stops and clears any
                        // such residue, or the remote ON pod would keep
                        // running and return at every Machine boot (review
                        // of PR #63).
                        if let Some(volume_key) = projects::volume_key(project_id) {
                            let names = crate::domain::units::catalog::project_unit_file_names(
                                &slug,
                                &volume_key,
                            );
                            if let Err(failure) = projects::blind_remove_identity(
                                podman,
                                &unit_paths.reference_dir,
                                &slug,
                                &names,
                            )
                            .await
                            {
                                log::warn!(
                                    "[Mode] Blind removal of {slug}'s residue failed: {failure}"
                                );
                                // Durable, like the deposited-copy failure
                                // paths: the in-memory error dies with the
                                // process while the durable flag already
                                // reads OFF, so nothing else would remember
                                // the possibly-running remote pod, the
                                // token routes the next resolution through
                                // the replayed-OFF stop (review of PR #63).
                                // A token that cannot be written is chained:
                                // the retry would not survive a relaunch.
                                let failure = match super::markers::mark_stop_pending(
                                    &unit_paths.reference_dir,
                                    &slug,
                                ) {
                                    Ok(()) => failure,
                                    Err(e) => ServiceError::InitFailed(format!(
                                        "{failure}; the stop-pending token of {slug} could not \
                                         be written: {e}"
                                    )),
                                };
                                first_failure.get_or_insert(failure);
                            }
                        }
                    }
                    Err(failure) => {
                        log::warn!("[Mode] Degraded switch-off of {slug} failed: {failure}");
                        first_failure.get_or_insert(failure);
                    }
                }
                // The project becomes native only once its pod is
                // verifiably off, here, only when the degraded switch-off
                // reported nothing wrong. It then renders to its PHP-FPM,
                // which must be up before the proxy points at it.
                if target == ProjectTarget::Native && first_failure.is_none() {
                    if let Err(failure) = purge_before_native(handles, project_id, steps).await {
                        log::warn!("[Mode] The project's caches were not purged: {failure}");
                        first_failure.get_or_insert(failure);
                    } else if let Err(failure) =
                        set_project_mode(pool, project_id, DevMode::Native).await
                    {
                        first_failure.get_or_insert(failure);
                    } else {
                        forget_copy_due(&unit_paths.reference_dir, &slug, project_id);
                        if let Err(failure) = ensure_native_fpm(pool, project_id, steps).await {
                            log::warn!("[Mode] The project's FPM did not start: {failure}");
                            first_failure.get_or_insert(failure);
                        }
                    }
                }
                if let Err(failure) = steps.apply_project_proxy().await {
                    log::warn!(
                        "[Mode] Applying the project proxy failed, the gesture continues: {failure}"
                    );
                    first_failure.get_or_insert(failure);
                }
                return first_failure.map_or(Ok(ProjectSwitch::Applied), Err);
            }
            Err(failure) => return Err(failure),
        };
        if enabled {
            let images = images::pinned_images(&pod.units());
            let references: Vec<String> = images
                .iter()
                .map(crate::domain::units::model::PinnedImage::reference)
                .collect();
            if ensured_images.as_ref() != Some(&references) {
                drop(guard);
                // Everything the pod is about to run is made present
                // explicitly, with progress, before any mutation
                // (ADR 0015). A failure here struck with no lock held: the
                // shared arbitration decides whether a completed transition
                // or a newer gesture owns the outcome (review of PR #63).
                if let Err(failure) = images::ensure_images_present(podman, &images, emitter).await
                {
                    return arbitrate_unlocked_failure(
                        pool,
                        mode_switch_lock,
                        project_id,
                        target,
                        &birth_write,
                        failure,
                    )
                    .await;
                }
                ensured_images = Some(references);
                continue;
            }
            if probed_images.as_ref() != Some(&references) {
                drop(guard);
                // The shared mount is probed with a spec resolved just
                // before the lock dropped (ADR 0014): probing the pre-pull
                // path would bind-mount, and resurrect, a directory
                // deleted during the pull (review of PR #63). Keyed on the
                // resolved images, not a boolean: a PHP change landing
                // while the lock was released re-resolves another image,
                // and the workload actually started must be the one that
                // was probed (review of PR #63). An unlocked failure goes
                // through the shared arbitration (review of PR #63).
                if let Err(failure) = steps.probe_project_write(&pod).await {
                    return arbitrate_unlocked_failure(
                        pool,
                        mode_switch_lock,
                        project_id,
                        target,
                        &birth_write,
                        failure,
                    )
                    .await;
                }
                probed_images = Some(references);
                continue;
            }
        }
        break (pod, guard);
    };

    // Every refusal is behind us, the Engine, the Machine, the pre-pull and
    // the write probe all passed, so the project becomes a container
    // project now, before the deposit that renders it (ADR 0025). A failure
    // past this point completes the gesture and then surfaces.
    //
    // Whether THIS gesture is what brings the project into the Container
    // mode is read here, before that write: only a project that was Native
    // carries its data across (ADR 0025). A redeposit, or a switch-on of a
    // project already in that mode, must never overwrite the member's
    // volume with what the native instance holds.
    let entering_container = if target.is_container() && target.is_explicit() {
        let entering = project_mode(pool, project_id).await? == DevMode::Native;
        // A tree the Machine names otherwise holds caches the host side
        // compiled with its own paths, the generation of a birth included:
        // purged before anything moves, a failure being the last refusal
        // while the project still runs where it did (ADR 0014).
        if (entering || target.is_birth()) && handles.platform.path_naming() != PathNaming::Identity
        {
            steps.purge_path_caches(&pod.path).await?;
        }
        // The mode cannot say a copy is due once it reads Container, and a
        // failure before the first backup leaves nothing else that does: a
        // token per member is written first, and a token that cannot be
        // written is the last refusal, a mode written without it being the
        // defect of issue #205 (ADR 0025). A token left on a project that
        // stays native is harmless, the next entry copies anyway.
        if entering {
            mark_copy_due(&unit_paths.reference_dir, &pod)?;
        }
        set_project_mode(pool, project_id, DevMode::Container).await?;
        // A tunnel Caddyfile is built for PHP-FPM only: it cannot serve a
        // project that runs in a pod, so the project's tunnel goes down with
        // the move.
        steps.stop_project_tunnel().await;
        // Its native Octane server goes down before the pod starts: one
        // server for one project, whatever the mode (ADR 0028).
        if entering {
            steps.stop_native_octane().await;
        }
        entering
    } else {
        false
    };

    // A reference copy pinned to another project's identity under this
    // slug is the ghost of a failed orphan cleanup: depositing over it
    // would adopt its still-running workload, the copy then identifies
    // THIS project, the sweeps stop classifying the pod as a ghost, and a
    // failed restart leaves the old workload serving under the new
    // project's name. The serialized orphan sweep runs first (the lock is
    // held), and the gesture refuses instead of depositing when the ghost
    // cannot be removed (review of PR #63).
    let volume_key = projects::volume_key(project_id).ok_or_else(|| {
        ServiceError::InvalidInput(format!("project {project_id} has an unusable id"))
    })?;
    if projects::foreign_identity_copy(&unit_paths.reference_dir, &pod.slug, &volume_key)?
        || projects::has_differing_tombstone(&unit_paths.reference_dir, &pod.slug, &volume_key)
    {
        projects::remove_orphan_project_units(podman, pool, &unit_paths.reference_dir).await?;
        steps.orphan_sweep_completed().await;
    }

    // Whether the pod may run on an outdated configuration, known up front:
    // the marker only advances below.
    let needing = !projects::pods_needing_reconciliation(
        std::slice::from_ref(&pod),
        &unit_paths.reference_dir,
    )
    .is_empty();

    // No failure past this point may leave the gesture half done: the
    // deposit, the service gesture and the proxy all run, then the first
    // failure surfaces so the UI can name it.
    let mut first_failure: Option<ServiceError> = None;

    // A member the .env no longer asks for is removed before the redeposit,
    // exactly like the mode switch and the startup rollout do: a dropped
    // database must not come back with the pod (review of PR #63).
    let stale = projects::stale_member_units(std::slice::from_ref(&pod), &unit_paths.reference_dir);
    let mut stale_removal_failed = false;
    if !stale.is_empty()
        && let Err(failure) = units::remove_units(podman, &stale, &unit_paths.reference_dir).await
    {
        log::warn!("[Mode] Removing the stale members failed, the gesture continues: {failure}");
        first_failure.get_or_insert(failure);
        stale_removal_failed = true;
    }

    // `None` after a broken boundary: nothing verifiably landed at all.
    let mut deposit_failed_files: Option<std::collections::HashSet<String>> = None;
    // A Garage member reads its configuration in a volume, which has to
    // hold the file before the member is even deposited: a member landed
    // without it would crash-loop at every Machine boot and every launch,
    // none of which writes that file (ADR 0025).
    let mut config_write_failed = false;
    if pod.enabled
        && let Err(failure) = super::garage_member::write_config(podman, &pod).await
    {
        log::warn!("[Mode] The Garage configuration was not written: {failure}");
        first_failure.get_or_insert(failure);
        config_write_failed = true;
    }
    let deposit_skipped = (stale_removal_failed || config_write_failed) && pod.enabled;
    if deposit_skipped {
        // An ON deposit would land an ENABLED pod definition beside the
        // surviving stale member: skipping the immediate start is not
        // enough, a Machine reboot would follow that definition and start
        // the replacement alongside the survivor on the same port. The
        // prior recorded rendering stays in place instead; the surfaced
        // failure plus the cleared marker below make the next gesture
        // retry the removal and the deposit together (review of PR #63).
        // An OFF deposit stays safe: disabled, nothing starts it at boot.
        log::warn!(
            "[Mode] Pod {} not redeposited: its stale members could not be removed, or its \
             Garage configuration could not be written",
            pod.slug
        );
    } else {
        // The static catalog travels with the pod: the pod joins the shared
        // network, and a Machine this gesture created, or one no launch has
        // reconciled since, holds no network file, so the Quadlet generator
        // would refuse the pod and its service would never exist. Already
        // there, it is rewritten in place, as every launch rewrites it.
        let mut deposit = units::delivered_units_on(podman.channel());
        deposit.extend(pod.units());
        match units::deposit_and_start(podman, &deposit, &unit_paths.reference_dir, None).await {
            Ok(mut outcome) => {
                if let Some(failure) = outcome.first_failure.take() {
                    log::warn!("[Mode] The deposit failed, the gesture continues: {failure}");
                    first_failure.get_or_insert(failure);
                }
                deposit_failed_files = Some(outcome.failed_files);
            }
            Err(boundary) => {
                log::warn!("[Mode] The deposit failed, the gesture continues: {boundary}");
                first_failure.get_or_insert(boundary);
            }
        }
    }
    let fully_deposited = deposit_failed_files.as_ref().is_some_and(|failed| {
        pod.units()
            .iter()
            .all(|unit| !failed.contains(&unit.file_name()))
    });
    // The Unit files whose rendering did NOT verifiably reach both the
    // Machine and the host copy under THIS gesture (a broken boundary means
    // none did): the recorded state must win over a half-landed one, so no
    // service gesture runs while any of them stands (review of PR #63).
    let failed_units: Vec<crate::domain::units::model::Unit> = match &deposit_failed_files {
        Some(failed) => pod
            .units()
            .into_iter()
            .filter(|unit| failed.contains(&unit.file_name()))
            .collect(),
        None => pod.units(),
    };

    // Whether THIS gesture's `.pod` rendering (the desired state itself)
    // verifiably reached both sides.
    let pod_recorded = deposit_failed_files.as_ref().is_some_and(|failed| {
        !failed.contains(&crate::domain::units::catalog::project_pod_file_name(
            &pod.slug,
        ))
    });
    // Whether this gesture verifiably left the pod stopped: only then may a
    // Native target commit its mode (ADR 0025).
    let mut pod_switched_off = false;
    let gesture = if deposit_skipped {
        // Nothing was deposited: the prior recorded rendering and the
        // Machine agree, there is nothing to repair and nothing safe to
        // start (review of PR #63).
        Ok(())
    } else if !failed_units.is_empty() && (pod.enabled || !pod_recorded) {
        // Repair path: each unrecorded file is re-pinned to its surviving
        // host copy, switching off with an unrecorded `.pod` then leaves
        // the pod running exactly as its recorded ON state says, switching
        // on starts nothing against a recorded OFF, or removed from the
        // Machine when no copy exists (a failed first deposit): an
        // untracked runnable Quadlet would escape the stop inventory, the
        // stale-member removal and the orphan sweep, all host-copy driven
        // (review of PR #63). The failure already surfaces; the next
        // gesture redeposits whole.
        log::warn!(
            "[Mode] Pod {}'s deposit did not fully land: repaired, no service gesture",
            pod.slug
        );
        repair_unrecorded_units(podman, unit_paths, &failed_units).await
    } else if !pod.enabled {
        // The OFF state IS recorded (the `.pod` advanced): a member whose
        // copy failed is repaired first, and the stop still runs,
        // suppressing it would leave the pod active with OFF recorded, and
        // the next startup's try-restart would keep it alive for good
        // (review of PR #63).
        let mut off_failure: Option<ServiceError> = None;
        if !failed_units.is_empty()
            && let Err(failure) = repair_unrecorded_units(podman, unit_paths, &failed_units).await
        {
            off_failure.get_or_insert(failure);
        }
        // Stopping the pod's service stops its members (the generator's
        // BindsTo); the deposited files and their desired state stay.
        match units::stop_units(podman, &[pod.pod_unit()]).await {
            Ok(()) => {
                // A stale stop-pending token from an earlier failed OFF is
                // resolved by this successful stop, and a token that
                // cannot be consumed folds into the failure: left standing,
                // it would later classify a manually started disabled pod
                // as a replayed OFF and stop it (review of PR #63).
                if let Err(e) =
                    super::markers::clear_stop_pending(&unit_paths.reference_dir, &pod.slug)
                {
                    log::warn!(
                        "[Mode] Stop-pending token of {} not consumed: {e}",
                        pod.slug
                    );
                    off_failure.get_or_insert(ServiceError::InitFailed(format!(
                        "the stop-pending token of {} could not be consumed: {e}",
                        pod.slug
                    )));
                }
                pod_switched_off = off_failure.is_none();
                off_failure.map_or(Ok(()), Err)
            }
            Err(stop_failure) => {
                // The OFF rendering landed but the pod kept running: a
                // relaunch would read it as a manually started stale
                // disabled pod, recycle it onto the OFF rendering and mark
                // it applied, running forever against the recorded state.
                // The desired state is reverted to ON so the running pod,
                // the copy and the UI agree; the stop failure surfaces and
                // the user retries (review of PR #63).
                let mut on_spec = pod.spec();
                on_spec.enabled = true;
                let on_rendering = crate::domain::units::catalog::project_pod(&on_spec).render();
                let pod_file = crate::domain::units::catalog::project_pod_file_name(&pod.slug);
                if let Err(revert) = units::redeposit_raw_file(
                    podman,
                    &pod_file,
                    &on_rendering,
                    &unit_paths.reference_dir,
                )
                .await
                {
                    log::warn!(
                        "[Mode] Reverting {} to its ON state failed: {revert}",
                        pod.slug
                    );
                    // A lost Machine connection fails the stop AND the
                    // remote reversion together: at least the HOST copy is
                    // restored to ON, the local write needs no Machine,
                    // so the next launch re-resolves the project as ON and
                    // reconciles, instead of try-restarting a "disabled"
                    // active pod forever (review of PR #63).
                    if let Err(e) = units::write_reference_copy(
                        &unit_paths.reference_dir,
                        &pod_file,
                        &on_rendering,
                    ) {
                        // BOTH reversions failed: copy and flag agree on
                        // OFF while the pod runs, and nothing else would
                        // remember the missing stop, the durable token
                        // routes the next bulk reconciliation through the
                        // replayed-OFF stop (review of PR #63).
                        log::warn!("[Mode] ON copy of {} not restored: {e}", pod.slug);
                        if let Err(e) =
                            super::markers::mark_stop_pending(&unit_paths.reference_dir, &pod.slug)
                        {
                            // Nothing durable remembers the missing stop
                            // any more: chained, so the caller knows the
                            // retry does not survive a relaunch (review of
                            // PR #63).
                            log::warn!(
                                "[Mode] Stop-pending token of {} not written: {e}",
                                pod.slug
                            );
                            return Err(ServiceError::InitFailed(format!(
                                "{stop_failure}; the stop-pending token of {} could not be \
written: {e}",
                                pod.slug
                            )));
                        }
                    }
                }
                Err(stop_failure)
            }
        }
    } else {
        let service = pod.pod_service();
        let started = if needing {
            units::restart_services(podman, std::slice::from_ref(&service)).await
        } else {
            units::start_services(podman, std::slice::from_ref(&service)).await
        };
        // The pod's service runs before its members serve: the gesture is
        // only done once every member and the network are active and each
        // data member answers (issues #361 and #362). A `start` on a pod
        // already running brings back no member that went down behind it:
        // the developer's own gesture then recycles the pod once, and a
        // pod that still does not serve fails the gesture like a start
        // that did not land.
        match started {
            Ok(()) => match steps.verify_serving(podman, &pod).await {
                Err(failure) if !needing => {
                    log::warn!(
                        "[Mode] Pod {} runs without serving ({failure}): restarting it",
                        pod.slug
                    );
                    match units::restart_services(podman, std::slice::from_ref(&service)).await {
                        Ok(()) => steps.verify_serving(podman, &pod).await,
                        Err(failure) => Err(failure),
                    }
                }
                verified => verified,
            },
            Err(failure) => Err(failure),
        }
    };
    let gesture_ok = gesture.is_ok();
    match gesture {
        Ok(()) => {
            // Only a pod whose every Unit verifiably landed, and whose
            // stale members are actually gone, may be marked applied;
            // anything else is retried by the next gesture. A failed write
            // SURFACES: reporting Applied would clear the pending error
            // while every later launch keeps restarting the healthy pod
            // against the same silent failure (review of PR #63).
            if fully_deposited && !stale_removal_failed {
                let incomplete = |e: ServiceError| {
                    log::warn!(
                        "[Mode] Reconciliation of {} did not complete: {e}",
                        pod.slug
                    );
                    ServiceError::InitFailed(format!(
                        "the reconciliation of {} did not complete: {e}",
                        pod.slug
                    ))
                };
                match super::database::reconcile_identity(podman, &unit_paths.reference_dir, &pod)
                    .await
                {
                    Ok(identity) => {
                        // The member is active and its identity reconciled:
                        // the project's data can now follow it (ADR 0025),
                        // before the other members, whose failure must not
                        // hold the copy back (issue #496). A pod switched
                        // off has no member to copy into, and keeps what it
                        // is owed until the gesture that switches it on.
                        if pod.enabled {
                            match data_copy::copy_into_member(
                                handles,
                                &pod,
                                unit_paths,
                                entering_container,
                            )
                            .await
                            {
                                // The schema dump follows the copy, which
                                // empties and refills the member (issue
                                // #153). A copy that failed is retried by the
                                // next gesture, and the load with it.
                                Ok(()) => {
                                    if let Err(e) =
                                        schema_dump::load_into_member(podman, &pod).await
                                    {
                                        // Its detail is a fixed phase, never
                                        // what a client said.
                                        log::warn!("[Mode] {e}");
                                        first_failure.get_or_insert(e);
                                    }
                                }
                                Err(e) => {
                                    log::warn!(
                                        "[Mode] The data of {} was not copied: {e}",
                                        pod.slug
                                    );
                                    first_failure.get_or_insert(e);
                                }
                            }
                        }
                        if identity == super::database::Identity::Reconciled
                            && let Err(e) = super::database::finish_members(
                                podman,
                                &unit_paths.reference_dir,
                                &pod,
                            )
                            .await
                        {
                            first_failure.get_or_insert(incomplete(e));
                        }
                    }
                    Err(e) => {
                        first_failure.get_or_insert(incomplete(e));
                    }
                }
            }
        }
        Err(failure) => {
            log::warn!(
                "[Mode] Pod {} failed, the gesture continues: {failure}",
                pod.slug
            );
            first_failure.get_or_insert(failure);
        }
    }
    // An enable that did not end in a successful start leaves any
    // pre-existing marker stale: the next launch would see an enabled
    // inactive pod WITH a marker, skip the retry reserved for marker-less
    // pods, and re-mark it applied while it stays down for good. Cleared,
    // so the launch retry can tell this from a pod stopped by hand (review
    // of PR #63).
    if pod.enabled
        && !(fully_deposited && !stale_removal_failed && gesture_ok)
        && let Err(e) = projects::clear_applied_marker(&unit_paths.reference_dir, &pod.slug)
    {
        // The marker outliving the failed gesture is its own failure: still
        // current after an app restart, a relaunch would treat the down pod
        // as previously applied and never retry the start. Chained into the
        // surfaced error even when the gesture already failed, the caller
        // must know the retry is NOT durable across a relaunch (review of
        // PR #63).
        log::warn!("[Mode] Applied marker of {} not invalidated: {e}", pod.slug);
        let invalidation = format!(
            "the applied marker of {} could not be invalidated: {e}",
            pod.slug
        );
        first_failure = Some(match first_failure.take() {
            Some(original) => ServiceError::InitFailed(format!("{original}; {invalidation}")),
            None => ServiceError::InitFailed(invalidation),
        });
    }

    // The project becomes native only once its pod is verifiably off: its
    // deposited file and its volumes are kept, and a stop that could not land
    // leaves it a CONTAINER project, where the launch reconciliation still
    // reaches it, and where its reverted ON state, its running pod and the
    // Proxy local still agree (ADR 0025). The mode is therefore the last
    // thing this gesture writes, and it renders to its PHP-FPM from here, so
    // the FPM must be up before the proxy points at it. Nothing stops, no
    // FPM ever stops for a mode, so this only ever adds the version this
    // project needs.
    if target == ProjectTarget::Native && pod_switched_off {
        if let Err(failure) = purge_before_native(handles, project_id, steps).await {
            // The pod is off and its OFF state recorded: the project stays a
            // container project switched off, which the proxy renders as
            // such, and the next native gesture purges again.
            log::warn!("[Mode] The project's caches were not purged: {failure}");
            first_failure.get_or_insert(failure);
        } else if let Err(failure) = set_project_mode(pool, project_id, DevMode::Native).await {
            log::warn!("[Mode] The project's mode was not persisted: {failure}");
            first_failure.get_or_insert(failure);
        } else {
            forget_copy_due(&unit_paths.reference_dir, &pod.slug, project_id);
            if let Err(failure) = ensure_native_fpm(pool, project_id, steps).await {
                log::warn!("[Mode] The project's FPM did not start: {failure}");
                first_failure.get_or_insert(failure);
            }
            // The pod is stopped: an Octane project's own server starts now,
            // before the proxy renders the project to it (ADR 0028). One that
            // does not start turns Octane off, and the proxy below renders
            // the project to the FPM started above.
            if pod.octane
                && let Err(failure) = steps.start_native_octane().await
            {
                log::warn!("[Mode] The project's native Octane server did not start: {failure}");
                first_failure.get_or_insert(failure);
            }
        }
    }

    // The Caddyfile follows the project's mode and its deposited desired
    // state whatever happened above: a partially failed gesture must not
    // leave the proxy serving the opposite of what the row and the reference
    // copies say.
    if let Err(failure) = steps.apply_project_proxy().await {
        log::warn!("[Mode] Applying the project proxy failed, the gesture continues: {failure}");
        first_failure.get_or_insert(failure);
    }

    first_failure.map_or(Ok(ProjectSwitch::Applied), Err)
}

/// Repairs the Unit files of a pod whose rendering did not verifiably land
/// under the current gesture: each one is re-pinned to its surviving host
/// copy (the recorded state wins), or removed from the Machine when no copy
/// exists, a failed first deposit must not leave an untracked runnable
/// Quadlet behind, invisible to the stop inventory, the stale-member
/// removal and the orphan sweep (review of PR #63). Every file is
/// attempted; the first failure surfaces.
pub(crate) async fn repair_unrecorded_units(
    podman: &impl PodmanPort,
    unit_paths: &UnitPaths,
    failed_units: &[crate::domain::units::model::Unit],
) -> Result<()> {
    let mut first_failure: Option<ServiceError> = None;
    let mut to_remove: Vec<crate::domain::units::model::Unit> = Vec::new();
    for unit in failed_units {
        let file_name = unit.file_name();
        match std::fs::read_to_string(unit_paths.reference_dir.join(&file_name)) {
            Ok(surviving_copy) => {
                if let Err(failure) = units::redeposit_raw_file(
                    podman,
                    &file_name,
                    &surviving_copy,
                    &unit_paths.reference_dir,
                )
                .await
                {
                    first_failure.get_or_insert(failure);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => to_remove.push(unit.clone()),
            Err(e) => {
                first_failure.get_or_insert(ServiceError::InitFailed(format!(
                    "unreadable pod reference copy {file_name}: {e}"
                )));
            }
        }
    }
    if !to_remove.is_empty()
        && let Err(failure) =
            units::remove_units(podman, &to_remove, &unit_paths.reference_dir).await
    {
        first_failure.get_or_insert(failure);
    }
    first_failure.map_or(Ok(()), Err)
}

/// Writes the copy-due token of every member the resolved pod carries the
/// project's data in, before the mode that would otherwise be the only
/// trace of the entry (ADR 0025).
fn mark_copy_due(reference_dir: &std::path::Path, pod: &projects::ProjectPod) -> Result<()> {
    for (member, volume) in pod.data_volumes() {
        copy_due::mark(reference_dir, &volume, member).map_err(|e| {
            ServiceError::CopyDueTokenNotWritten {
                name: pod.slug.clone(),
                detail: e.to_string(),
            }
        })?;
    }
    Ok(())
}

/// Consumes what is left of a project's copy-due tokens once it is native
/// again: a member whose token still stood came back without a copy, its
/// native instance being the only truth, and the next entry writes its own
/// (ADR 0025), along with the witnesses of its copies. Only logged: a
/// token surviving on a native project is harmless, that entry copies
/// anyway.
fn forget_copy_due(reference_dir: &std::path::Path, slug: &str, project_id: &str) {
    let Some(volume_key) = projects::volume_key(project_id) else {
        return;
    };
    for member in copy_due::CopyMember::ALL {
        if let Err(e) = copy_due::clear(reference_dir, slug, &volume_key, member) {
            log::warn!("[Mode] Copy-due token of {slug} not consumed: {e}");
        }
    }
    // The witnesses of its copies go too: the next entry copies anyway and
    // witnesses its own.
    if let Err(e) = copy_witness::forget(reference_dir, slug, &volume_key) {
        log::warn!("[Mode] Copy witnesses of {slug} not dropped: {e}");
    }
}

/// Purges the caches a pod compiled with the paths the Machine names the
/// tree by, before the Native mode is written and the host side serves the
/// project (ADR 0014). Only a project leaving the Container mode, the pod
/// verifiably off, and only where the naming is not the path identity.
async fn purge_before_native(
    handles: &ModeHandles<'_, impl PodmanPort>,
    project_id: &str,
    steps: &mut impl ProjectSwitchSteps,
) -> Result<()> {
    if handles.platform.path_naming() == PathNaming::Identity {
        return Ok(());
    }
    let project =
        crate::domain::projects::repository::SqliteProjectRepository::new(handles.pool.clone())
            .get_by_id(project_id)
            .await
            .map_err(|e| ServiceError::InvalidInput(e.to_string()))?;
    if project.mode != DevMode::Container {
        return Ok(());
    }
    steps
        .purge_path_caches(std::path::Path::new(&project.path))
        .await
}

/// Persists the project's mode (ADR 0025), under the mode switch lock the
/// caller holds.
async fn set_project_mode(pool: &SqlitePool, project_id: &str, mode: DevMode) -> Result<()> {
    crate::domain::projects::repository::SqliteProjectRepository::new(pool.clone())
        .set_mode(project_id, mode)
        .await
        .map_err(|e| ServiceError::InvalidInput(e.to_string()))
}

/// Starts the PHP-FPM a project needs once it runs natively. The `default`
/// sentinel needs nothing: the default version's FPM runs for every launch,
/// whatever the projects say.
async fn ensure_native_fpm(
    pool: &SqlitePool,
    project_id: &str,
    steps: &mut impl ProjectSwitchSteps,
) -> Result<()> {
    let version = crate::domain::projects::repository::SqliteProjectRepository::new(pool.clone())
        .get_by_id(project_id)
        .await
        .map_err(|e| ServiceError::InvalidInput(e.to_string()))?
        .php_version;
    if version == crate::domain::projects::model::VERSION_DEFAULT {
        return Ok(());
    }
    steps.ensure_project_fpm(&version).await
}

/// Switches off a project whose spec cannot resolve, from the deposited
/// identity alone: the reference copy is redeposited with its `[Install]`
/// section stripped, the section's absence IS the off state (ADR 0017),
/// then the pod is stopped. Any failure re-pins the remote file to the
/// surviving ON copy and completes without stopping (or after the failed
/// stop): the recorded state, the proxy and the running pod must stay
/// consistent, a stop completed over an unrecorded OFF would leave the
/// proxy routing to a stopped pod and a later startup redepositing ON
/// without a start (review of PR #63). A project never deposited is off
/// already: nothing runs for it, and `Ok(false)` tells the caller nothing
/// was mutated, no startup snapshot needs superseding. The applied marker
/// is left as it is: the next resolution of the project (its tree back, or
/// a deletion) settles it.
async fn switch_off_deposited_pod(
    podman: &impl PodmanPort,
    unit_paths: &UnitPaths,
    slug: &str,
) -> Result<bool> {
    let file_name = crate::domain::units::catalog::project_pod_file_name(slug);
    let path = unit_paths.reference_dir.join(&file_name);
    let content = match std::fs::read_to_string(&path) {
        Ok(content) => content,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => {
            return Err(ServiceError::InitFailed(format!(
                "unreadable pod reference copy {}: {e}",
                path.display()
            )));
        }
    };
    let stripped = projects::strip_install_section(&content);
    // Returns whether the ON state was restored anywhere (remote or at
    // least the host copy): with BOTH restorations failed, the copy stays
    // OFF and only a durable token can remember the missing stop (review
    // of PR #63).
    let repin_on = || async {
        if let Err(revert) =
            units::redeposit_raw_file(podman, &file_name, &content, &unit_paths.reference_dir).await
        {
            log::warn!("[Mode] Re-pinning {file_name} to its ON copy failed: {revert}");
            // The Machine may be unreachable entirely: at least the HOST
            // copy keeps (or regains) the ON state, so the next launch
            // re-resolves the project as ON and reconciles (review of
            // PR #63).
            if let Err(e) =
                units::write_reference_copy(&unit_paths.reference_dir, &file_name, &content)
            {
                log::warn!("[Mode] ON copy of {file_name} not restored: {e}");
                return false;
            }
        }
        true
    };
    if let Err(failure) =
        units::redeposit_raw_file(podman, &file_name, &stripped, &unit_paths.reference_dir).await
    {
        log::warn!(
            "[Mode] Degraded redeposit of {file_name} failed: re-pinned to the ON copy, no stop"
        );
        repin_on().await;
        return Err(failure);
    }
    let stem = file_name.trim_suffix(".pod");
    if let Err(failure) = units::stop_units(
        podman,
        &[crate::domain::units::model::PodUnit::new(stem).into()],
    )
    .await
    {
        log::warn!("[Mode] Degraded stop of {stem} failed: re-pinned to the ON copy");
        if !repin_on().await {
            // Copy and flag agree on OFF while the pod runs: the token is
            // the only memory of the missing stop, a failed write chains,
            // the retry not surviving a relaunch otherwise (review of
            // PR #63).
            if let Err(e) = super::markers::mark_stop_pending(&unit_paths.reference_dir, slug) {
                log::warn!("[Mode] Stop-pending token of {slug} not written: {e}");
                return Err(ServiceError::InitFailed(format!(
                    "{failure}; the stop-pending token of {slug} could not be written: {e}"
                )));
            }
        }
        return Err(failure);
    }
    // The stale stop-pending token of an earlier failed OFF is resolved by
    // this successful degraded stop, left standing, a bulk reconciliation
    // would later stop a manually started pod as a still-failed OFF; a
    // consumption failure propagates like the regular path (review of
    // PR #63).
    super::markers::clear_stop_pending(&unit_paths.reference_dir, slug).map_err(|e| {
        ServiceError::InitFailed(format!(
            "the stop-pending token of {slug} could not be consumed: {e}"
        ))
    })?;
    Ok(true)
}

#[cfg(test)]
mod tests;
