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
                                let failure = match projects::mark_stop_pending(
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
        // Resolve once more from the file actually installed. The template
        // was only a preview for the pull and write probe.
        if target == ProjectTarget::Container(true) && projects::seed_compiled_env(&pod)? {
            continue;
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
        // A compiled project has no native deployment to copy from.
        let entering =
            pod.runtime.is_php() && project_mode(pool, project_id).await? == DevMode::Native;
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
                if let Err(e) = projects::clear_stop_pending(&unit_paths.reference_dir, &pod.slug) {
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
                            projects::mark_stop_pending(&unit_paths.reference_dir, &pod.slug)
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
        // Compiled code changes without changing the Unit files. Only an
        // explicit start asks for a rebuild, never a background reconciliation.
        let restart =
            needing || (!pod.runtime.is_php() && target == ProjectTarget::Container(true));
        let started = if restart {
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
                Err(failure) if !restart => {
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
    let stem = file_name.strip_suffix(".pod").unwrap_or(&file_name);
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
            if let Err(e) = projects::mark_stop_pending(&unit_paths.reference_dir, slug) {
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
    projects::clear_stop_pending(&unit_paths.reference_dir, slug).map_err(|e| {
        ServiceError::InitFailed(format!(
            "the stop-pending token of {slug} could not be consumed: {e}"
        ))
    })?;
    Ok(true)
}

#[cfg(test)]
mod tests {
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

        async fn native_builds(
            &mut self,
            asked: super::super::native_plan::SharedUse,
        ) -> NativeBuilds {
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
    async fn project_storing_on_s3(
        pool: &SqlitePool,
        name: &str,
    ) -> crate::domain::projects::Project {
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

    #[sqlx::test]
    async fn a_platform_without_a_native_garage_gets_the_member_configured_then_initialized(
        pool: SqlitePool,
    ) {
        // The gesture asks the platform once, and only about the service
        // the project uses with no member deposited. The answer gives the
        // pod its Garage member: its image is made present with the PHP
        // one, its configuration is written before the pod starts, and its
        // cluster is initialized once the member is up (ADR 0025).
        let (_unit_dir, unit_paths) = test_unit_paths();
        let project = project_storing_on_s3(&pool, "storing").await;
        claim_port(&pool, &project.id, 20778).await;
        let active = || crate::infra::podman::CommandOutput {
            code: Some(0),
            stdout: "active\n".into(),
            stderr: String::new(),
        };
        let status = || crate::infra::podman::CommandOutput {
            code: Some(0),
            stdout: "563e1ac825ee3323  storing  127.0.0.1:3901  NO ROLE ASSIGNED\n".into(),
            stderr: String::new(),
        };
        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // image exists: php
            .ssh_output(ok_ssh()) // image exists: garage
            .ssh_output(ok_ssh()) // the configuration, through tee
            .ssh_output(ok_ssh()) // batched deposit
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()) // restart of the pod
            .ssh_output(active()) // the member has settled
            .ssh_output(status()) // ready
            .ssh_output(status()) // node id
            .ssh_output(ok_ssh()) // layout assign
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(0),
                stdout: "    garage layout apply --version 1\n".into(),
                stderr: String::new(),
            }) // layout show, the role change staged
            .ssh_output(ok_ssh()) // layout apply
            .ssh_output(ok_ssh()) // key import
            .ssh_output(ok_ssh()) // key allow
            .ssh_output(ok_ssh()) // bucket create
            .ssh_output(ok_ssh()); // bucket allow
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = RecordingProjectSteps {
            native_builds: Some(NativeBuilds {
                garage: false,
                ..NativeBuilds::all_served()
            }),
            intent_read_while_asked: Some((&pool, project.id.clone())),
            ..RecordingProjectSteps::default()
        };

        switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: Platform::MACOS_ARM64,
            },
            &project.id,
            ProjectTarget::Container(true),
            &mut steps,
        )
        .await
        .expect("the gesture succeeds");

        // The probe can outlast the process. An ON intent already durable
        // by then would have the next launch start the pod without the
        // member, no token written yet: the intent follows the answer.
        assert_eq!(steps.born_on_while_asked, Some(false));
        assert_eq!(
            steps.asked,
            [super::super::native_plan::SharedUse {
                typesense: false,
                garage: true,
            }],
            "one question, about the one service the project uses"
        );
        let words = |call: &PodmanCall| match call {
            PodmanCall::Ssh { command, .. } => command.join(" "),
            other => panic!("unexpected {other:?}"),
        };
        let calls = podman.calls();
        assert_eq!(calls.len(), 16);
        assert_eq!(
            words(&calls[1]),
            format!(
                "podman image exists {}",
                crate::domain::units::catalog::garage_image().reference()
            )
        );
        assert_eq!(words(&calls[2]), "sh");
        assert!(
            calls[2]
                .script_var("VOLUME")
                .is_some_and(|volume| volume.starts_with("fadogen-storing-")),
            "the configuration is written into the member's volume: {:?}",
            calls[2].script()
        );
        assert!(
            matches!(&calls[3], PodmanCall::Ssh { stdin: Some(_), .. }),
            "the member is only deposited once its configuration is written"
        );
        assert_eq!(
            words(&calls[5]),
            "systemctl --user restart fadogen-storing-pod.service"
        );
        assert_eq!(
            words(&calls[6]),
            "systemctl --user is-active fadogen-storing-garage.service"
        );
        assert!(
            words(&calls[7]).ends_with("'status'"),
            "{}",
            words(&calls[7])
        );
        assert!(
            words(&calls[15]).contains("'bucket' 'allow'"),
            "{}",
            words(&calls[15])
        );
        // The deposit carried the member, and the pod is applied.
        assert!(
            unit_paths
                .reference_dir
                .join("fadogen-storing-garage.container")
                .exists()
        );
        assert!(projects::has_applied_marker(&unit_paths.reference_dir, "storing").unwrap());

        // The member is now deposited: the next gesture asks nothing, and
        // keeps it whatever the platform would have answered.
        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh())
            .ssh_output(ok_ssh())
            .ssh_output(ok_ssh())
            .ssh_output(ok_ssh())
            .ssh_output(ok_ssh())
            .ssh_output(ok_ssh())
            .ssh_output(active())
            .ssh_output(status())
            .ssh_output(status())
            .ssh_output(ok_ssh())
            .ssh_output(ok_ssh())
            .ssh_output(ok_ssh())
            .ssh_output(ok_ssh())
            .ssh_output(ok_ssh())
            .ssh_output(ok_ssh())
            .ssh_output(ok_ssh());
        let mut steps = RecordingProjectSteps::default();
        switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: Platform::MACOS_ARM64,
            },
            &project.id,
            ProjectTarget::Container(true),
            &mut steps,
        )
        .await
        .expect("the gesture succeeds");
        assert!(steps.asked.is_empty(), "{:?}", steps.asked);
        assert!(
            podman
                .calls()
                .iter()
                .any(|call| words(call).contains("/garage")),
            "the deposited member is still driven"
        );
    }

    #[test]
    fn only_the_developers_own_switch_on_asks_the_platform() {
        // The internal redeposits loop over every project, and a probe per
        // project behind an offline host would queue ten seconds each. A
        // pod switched off, or a project leaving for the native side, gains
        // no member.
        assert!(ProjectTarget::Container(true).asks_the_platform());
        // A birth asks nothing either: it carries what its creation read.
        let birth = ProjectTarget::at_birth(DevMode::Container, None, NativeBuilds::all_served())
            .expect("a birth gesture");
        assert!(!birth.asks_the_platform());
        assert!(!ProjectTarget::Container(false).asks_the_platform());
        assert!(!ProjectTarget::ContainerRecorded.asks_the_platform());
        assert!(!ProjectTarget::Native.asks_the_platform());
    }

    #[sqlx::test]
    async fn a_birth_follows_the_native_builds_its_creation_read(pool: SqlitePool) {
        // The creation already planned on the answer, installing no native
        // Garage and creating no bucket: a birth that asked again and got
        // no answer would deposit a pod without the member the project was
        // created to run on. The platform double below would answer "all
        // served", and is never asked.
        let (_unit_dir, unit_paths) = test_unit_paths();
        let project = project_storing_on_s3(&pool, "newborn").await;
        claim_port(&pool, &project.id, 20780).await;
        let active = crate::infra::podman::CommandOutput {
            code: Some(0),
            stdout: "active\n".into(),
            stderr: String::new(),
        };
        let status = || crate::infra::podman::CommandOutput {
            code: Some(0),
            stdout: "563e1ac825ee3323  newborn  127.0.0.1:3901  NO ROLE ASSIGNED\n".into(),
            stderr: String::new(),
        };
        let mut podman = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // image exists: php
            .ssh_output(ok_ssh()) // image exists: garage
            .ssh_output(ok_ssh()) // the configuration
            .ssh_output(ok_ssh()) // batched deposit
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()) // restart of the pod
            .ssh_output(active)
            .ssh_output(status())
            .ssh_output(status());
        for _ in 0..7 {
            podman = podman.ssh_output(ok_ssh());
        }
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = RecordingProjectSteps::default();
        let birth = ProjectTarget::at_birth(
            DevMode::Container,
            None,
            NativeBuilds {
                garage: false,
                ..NativeBuilds::all_served()
            },
        )
        .expect("a birth gesture");

        switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: Platform::MACOS_ARM64,
            },
            &project.id,
            birth,
            &mut steps,
        )
        .await
        .expect("the gesture succeeds");

        assert!(steps.asked.is_empty(), "{:?}", steps.asked);
        assert!(
            unit_paths
                .reference_dir
                .join("fadogen-newborn-garage.container")
                .exists(),
            "the member the creation counted on is deposited"
        );
        // The birth made what it was owed durable before anything else: had
        // it failed before this deposit, the launch pass would still have
        // known. The deposited copy decides from here, and the next
        // resolution consumes the token.
        let owed = |member| {
            super::super::member_owed::is_owed(
                &unit_paths.reference_dir,
                "newborn",
                &projects::volume_key(&project.id).unwrap(),
                member,
            )
            .unwrap()
        };
        assert!(owed(super::super::member_owed::SharedMember::Garage));
        projects::resolve_project_pods(
            &pool,
            &unit_paths.reference_dir,
            &unit_paths.php_settings_root,
        )
        .await
        .unwrap();
        assert!(!owed(super::super::member_owed::SharedMember::Garage));
    }

    #[sqlx::test]
    async fn a_service_the_env_starts_using_during_a_probe_is_asked_about_too(pool: SqlitePool) {
        // The probe runs with the lock released. A `.env` saved meanwhile,
        // from Typesense to Garage here, is what the resolution then reads:
        // an answer that never covered Garage must not deposit the pod
        // without it, so the gesture asks again, about both.
        let (_unit_dir, unit_paths) = test_unit_paths();
        let project = project_storing_on_s3(&pool, "resaved").await;
        claim_port(&pool, &project.id, 20781).await;
        let env = std::path::Path::new(&project.path).join(".env");
        let storing = std::fs::read_to_string(&env).unwrap();
        std::fs::write(
            &env,
            "SCOUT_DRIVER=typesense\nTYPESENSE_HOST=127.0.0.1\n\
             TYPESENSE_API_KEY=fadogen-typesense-key\n",
        )
        .unwrap();
        let active = crate::infra::podman::CommandOutput {
            code: Some(0),
            stdout: "active\n".into(),
            stderr: String::new(),
        };
        let status = || crate::infra::podman::CommandOutput {
            code: Some(0),
            stdout: "563e1ac825ee3323  resaved  127.0.0.1:3901  NO ROLE ASSIGNED\n".into(),
            stderr: String::new(),
        };
        let mut podman = ScriptedPodman::new();
        for _ in 0..6 {
            podman = podman.ssh_output(ok_ssh());
        }
        podman = podman
            .ssh_output(active)
            .ssh_output(status())
            .ssh_output(status());
        for _ in 0..7 {
            podman = podman.ssh_output(ok_ssh());
        }
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = RecordingProjectSteps {
            native_builds: Some(NativeBuilds {
                typesense: false,
                garage: false,
                ..NativeBuilds::all_served()
            }),
            env_saved_meanwhile: Some((env, storing)),
            ..RecordingProjectSteps::default()
        };

        switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: Platform::MACOS_ARM64,
            },
            &project.id,
            ProjectTarget::Container(true),
            &mut steps,
        )
        .await
        .expect("the gesture succeeds");

        use super::super::native_plan::SharedUse;
        assert_eq!(
            steps.asked,
            [
                SharedUse {
                    typesense: true,
                    garage: false,
                },
                SharedUse {
                    typesense: true,
                    garage: true,
                },
            ]
        );
        let deposited = |name: &str| unit_paths.reference_dir.join(name).exists();
        assert!(deposited("fadogen-resaved-garage.container"));
        assert!(!deposited("fadogen-resaved-typesense.container"));
    }

    #[sqlx::test]
    async fn a_newer_gesture_completed_during_the_probe_supersedes_this_one(pool: SqlitePool) {
        // The probe runs with the lock released and before this gesture has
        // recorded its own revision. An OFF that completes meanwhile is the
        // newer decision: resuming would switch the pod back on over it.
        let (_unit_dir, unit_paths) = test_unit_paths();
        let project = project_storing_on_s3(&pool, "overtaken").await;
        let podman = ScriptedPodman::new();
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = RecordingProjectSteps {
            intent_read_while_asked: Some((&pool, project.id.clone())),
            newer_off_while_asked: true,
            ..RecordingProjectSteps::default()
        };

        let outcome = switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: Platform::MACOS_ARM64,
            },
            &project.id,
            ProjectTarget::Container(true),
            &mut steps,
        )
        .await;

        assert!(
            matches!(outcome, Err(ServiceError::GestureSuperseded)),
            "{outcome:?}"
        );
        assert!(podman.calls().is_empty());
        assert!(
            !projects::birth_state(&pool, &project.id).await.unwrap().0,
            "the newer OFF stands"
        );
    }

    #[sqlx::test]
    async fn a_question_that_cannot_be_put_refuses_the_switch_on(pool: SqlitePool) {
        // An unreadable `.env` here and a readable one a moment later, at
        // the resolution, would deposit the pod under "all served" without
        // the member it needs. The gesture refuses instead, before its ON
        // intent is durable and before the Engine is touched.
        let (_unit_dir, unit_paths) = test_unit_paths();
        let project = project_storing_on_s3(&pool, "unasked").await;
        let env = std::path::Path::new(&project.path).join(".env");
        std::fs::remove_file(&env).unwrap();
        std::fs::create_dir(&env).unwrap();
        let podman = ScriptedPodman::new();
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = RecordingProjectSteps::default();

        switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: Platform::MACOS_ARM64,
            },
            &project.id,
            ProjectTarget::Container(true),
            &mut steps,
        )
        .await
        .expect_err("the gesture refuses");

        assert!(steps.steps.is_empty(), "{:?}", steps.steps);
        assert!(!projects::birth_state(&pool, &project.id).await.unwrap().0);
    }

    #[sqlx::test]
    async fn a_garage_configuration_that_cannot_be_written_deposits_no_member(pool: SqlitePool) {
        // No launch and no Machine boot writes that file: a member landed
        // without it would crash-loop until the next gesture (ADR 0025).
        let (_unit_dir, unit_paths) = test_unit_paths();
        let project = project_storing_on_s3(&pool, "unwritten").await;
        claim_port(&pool, &project.id, 20779).await;
        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // image exists: php
            .ssh_output(ok_ssh()) // image exists: garage
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(125),
                stdout: String::new(),
                stderr: "no space left on device".into(),
            });
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = RecordingProjectSteps {
            native_builds: Some(NativeBuilds {
                garage: false,
                ..NativeBuilds::all_served()
            }),
            ..RecordingProjectSteps::default()
        };

        let failure = switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: Platform::MACOS_ARM64,
            },
            &project.id,
            ProjectTarget::Container(true),
            &mut steps,
        )
        .await
        .expect_err("the gesture surfaces the refusal");

        assert!(
            failure.to_string().contains("no space left on device"),
            "{failure}"
        );
        assert_eq!(podman.calls().len(), 3, "nothing was deposited nor started");
        assert!(
            !unit_paths
                .reference_dir
                .join("fadogen-unwritten-garage.container")
                .exists()
        );
        // The gesture's answer outlives its failure: the launch pass, which
        // asks nothing, still resolves the pod with its member, where it
        // would otherwise have deposited it without one for good.
        let pods = projects::resolve_project_pods(
            &pool,
            &unit_paths.reference_dir,
            &unit_paths.php_settings_root,
        )
        .await
        .unwrap()
        .pods;
        assert!(pods[0].garage_member.is_some());
    }

    #[sqlx::test]
    async fn a_switch_on_whose_pod_does_not_serve_fails_and_records_nothing_applied(
        pool: SqlitePool,
    ) {
        // Issue #362: the pod's service started, the network it joins did
        // not. The gesture names the unit instead of reporting success, and
        // leaves no applied marker, so the next launch comes back to it.
        let (_unit_dir, unit_paths) = test_unit_paths();
        let alpha = create_project(&pool, "alpha", "8.4").await;
        claim_port(&pool, &alpha.id, 20777).await;
        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // image exists php: present
            .ssh_output(ok_ssh()) // batched deposit of the pod and its member
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()) // restart fadogen-alpha-pod.service
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(3),
                stdout: "active\ninactive\n".into(),
                stderr: String::new(),
            }); // is-active of the PHP member and the network
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = RecordingProjectSteps {
            verify_serving_for_real: true,
            ..RecordingProjectSteps::default()
        };

        let failure = switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: Platform::MACOS_ARM64,
            },
            &alpha.id,
            ProjectTarget::Container(true),
            &mut steps,
        )
        .await
        .expect_err("a pod that does not serve fails the gesture");

        assert!(
            matches!(&failure, ServiceError::UnitFailed { name, .. } if name == "fadogen-network.service"),
            "{failure:?}"
        );
        assert_eq!(
            podman.calls()[4],
            PodmanCall::ssh(&[
                "systemctl",
                "--user",
                "is-active",
                "fadogen-alpha-php.service",
                "fadogen-network.service",
            ])
        );
        assert!(!projects::has_applied_marker(&unit_paths.reference_dir, "alpha").unwrap());
        // The proxy still follows the recorded state, like after any
        // failure past the deposit.
        assert_eq!(steps.steps.last(), Some(&PStep::ApplyProxy));
    }

    #[sqlx::test]
    async fn switch_project_on_deposits_with_install_reloads_then_starts(pool: SqlitePool) {
        // Switching a project on IS the enablement gesture of ADR 0017:
        // redeposit the pod file WITH its [Install] section, daemon-reload,
        // then explicitly start the pod's service, the reload never starts
        // anything. The reference copy then carries the desired state for
        // every later redeposit, and the Caddyfile follows it.
        let (_unit_dir, unit_paths) = test_unit_paths();
        let alpha = create_project(&pool, "alpha", "8.4").await;
        claim_port(&pool, &alpha.id, 20777).await;
        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // image exists php: present
            .ssh_output(ok_ssh()) // batched deposit of the pod and its member
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()); // restart fadogen-alpha-pod.service (no marker yet)
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = RecordingProjectSteps::default();

        switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: Platform::MACOS_ARM64,
            },
            &alpha.id,
            ProjectTarget::Container(true),
            &mut steps,
        )
        .await
        .expect("the gesture succeeds");

        let calls = podman.calls();
        assert_eq!(calls.len(), 4);
        assert_eq!(
            calls[0],
            PodmanCall::ssh(&[
                "podman",
                "image",
                "exists",
                "docker.io/serversideup/php:8.4.28-frankenphp-v5.2.4",
            ])
        );
        // The shared network rides in the batch of the pod that joins it,
        // ahead of it: on a Machine no launch has reconciled, nothing else
        // deposits it, and the generator refuses a pod whose network is
        // missing.
        let PodmanCall::Ssh {
            stdin: Some(script),
            ..
        } = &calls[1]
        else {
            panic!(
                "the deposit is one script on standard input: {:?}",
                calls[1]
            );
        };
        let script = String::from_utf8_lossy(script);
        let network = units::delivered_units_on(Channel::Machine);
        assert_eq!(network.len(), 1);
        let network_at = script
            .find(&format!("'{}'", network[0].file_name()))
            .expect("the network file is in the batch");
        assert!(script.contains(&network[0].render()));
        let pod_at = script
            .find("'fadogen-alpha.pod'")
            .expect("the pod file is in the batch");
        assert!(network_at < pod_at);
        assert!(unit_paths.reference_dir.join("fadogen.network").is_file());
        assert_eq!(
            calls[2],
            PodmanCall::ssh(&["systemctl", "--user", "daemon-reload"])
        );
        // No applied marker yet: the reconciliation gesture is a restart (a
        // cold-booted instance gets recycled onto the fresh files; identical
        // to a start on a stopped pod).
        assert_eq!(
            calls[3],
            PodmanCall::ssh(&[
                "systemctl",
                "--user",
                "restart",
                "fadogen-alpha-pod.service"
            ])
        );
        // The images were ensured, then the write probe ran; the mutation
        // superseded any in-flight startup snapshot, a pending startup
        // rollout must not redeposit its older desired state over this
        // gesture (review of PR #63), then the proxy followed the new
        // desired state.
        assert_eq!(
            steps.steps,
            vec![
                // The Engine and the Machine are made ready on demand, by
                // the first project that needs them (ADR 0025), then the
                // images are ensured, the write probe runs, the project's
                // tunnel goes down (its Caddyfile is PHP-FPM only), the
                // started pod is checked to serve, and the proxy follows
                // the new desired state.
                PStep::EnsureRuntime,
                PStep::Probe("alpha".into()),
                PStep::StopTunnel,
                PStep::VerifyServing("alpha".into()),
                PStep::ApplyProxy
            ]
        );
        // The explicit gesture made its decision durable in the birth flag
        // first: a copy-less resolution after any later failure births the
        // project exactly as asked (review of PR #63).
        assert!(
            crate::domain::projects::repository::SqliteProjectRepository::new(pool.clone())
                .get_by_id(&alpha.id)
                .await
                .unwrap()
                .container_born_on
        );
        // The reference copy IS the desired state (ADR 0017).
        let reference =
            std::fs::read_to_string(unit_paths.reference_dir.join("fadogen-alpha.pod")).unwrap();
        assert!(reference.contains("[Install]\nWantedBy=default.target"));
        assert!(
            projects::project_is_switched_on(
                &unit_paths.reference_dir,
                "alpha",
                &projects::volume_key(&alpha.id).unwrap(),
            )
            .unwrap()
        );
        assert!(
            unit_paths
                .reference_dir
                .join("fadogen-alpha.applied")
                .is_file()
        );
    }

    #[test]
    fn only_a_project_created_in_container_mode_gets_a_birth_gesture() {
        assert_eq!(
            ProjectTarget::at_birth(
                DevMode::Container,
                Some(CacheEngine::Valkey),
                NativeBuilds::all_served()
            ),
            Some(ProjectTarget::Born {
                cache: Some(CacheEngine::Valkey),
                native_builds: NativeBuilds::all_served(),
            })
        );
        assert_eq!(
            ProjectTarget::at_birth(DevMode::Container, None, NativeBuilds::all_served()),
            Some(ProjectTarget::Born {
                cache: None,
                native_builds: NativeBuilds::all_served(),
            })
        );
        assert_eq!(
            ProjectTarget::at_birth(
                DevMode::Native,
                Some(CacheEngine::Valkey),
                NativeBuilds::all_served()
            ),
            None
        );
    }

    #[sqlx::test]
    async fn the_birth_gesture_deposits_the_pod_switched_on_and_starts_it(pool: SqlitePool) {
        let (_unit_dir, unit_paths) = test_unit_paths();
        let alpha = create_project(&pool, "alpha", "8.4").await;
        claim_port(&pool, &alpha.id, 20777).await;
        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // image exists php: present
            .ssh_output(ok_ssh()) // batched deposit of the pod and its member
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()); // restart fadogen-alpha-pod.service
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = RecordingProjectSteps::default();

        switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: Platform::MACOS_ARM64,
            },
            &alpha.id,
            ProjectTarget::at_birth(DevMode::Container, None, NativeBuilds::all_served())
                .expect("a birth gesture"),
            &mut steps,
        )
        .await
        .expect("the birth gesture succeeds");

        let calls = podman.calls();
        assert_eq!(calls.len(), 4);
        assert!(matches!(&calls[1], PodmanCall::Ssh { stdin: Some(_), .. }));
        assert_eq!(
            calls[3],
            PodmanCall::ssh(&[
                "systemctl",
                "--user",
                "restart",
                "fadogen-alpha-pod.service"
            ])
        );
        let reference =
            std::fs::read_to_string(unit_paths.reference_dir.join("fadogen-alpha.pod")).unwrap();
        assert!(reference.contains("[Install]\nWantedBy=default.target"));
        assert!(
            crate::domain::projects::repository::SqliteProjectRepository::new(pool.clone())
                .get_by_id(&alpha.id)
                .await
                .unwrap()
                .container_born_on
        );
    }

    #[sqlx::test]
    async fn switch_project_on_sweeps_a_ghost_copy_before_depositing(pool: SqlitePool) {
        // A reference copy left under this slug by a failed orphan cleanup
        // carries ANOTHER identity: depositing over it would adopt the
        // ghost's still-running workload, the copy would then identify
        // THIS project and the sweeps would stop classifying the pod as a
        // ghost. The serialized orphan sweep runs first, and only then does
        // the gesture deposit its own rendering (review of PR #63).
        let (_unit_dir, unit_paths) = test_unit_paths();
        let alpha = create_project(&pool, "ghostgate", "8.4").await;
        claim_port(&pool, &alpha.id, 20777).await;
        std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
        std::fs::write(
            unit_paths.reference_dir.join("fadogen-ghostgate.pod"),
            "# FadogenProject=deadbeef\n[Pod]\nPodName=fadogen-ghostgate\n\n[Install]\nWantedBy=default.target\n",
        )
        .unwrap();
        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // image exists php: present
            .ssh_output(ok_ssh()) // sweep: stop the ghost pod service
            .ssh_output(ok_ssh()) // sweep: rm -f the ghost file
            .ssh_output(ok_ssh()) // sweep: daemon-reload
            .ssh_output(ok_ssh()) // batched deposit of the pod and its member
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()); // restart fadogen-ghostgate-pod.service
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = RecordingProjectSteps::default();

        switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: Platform::MACOS_ARM64,
            },
            &alpha.id,
            ProjectTarget::Container(true),
            &mut steps,
        )
        .await
        .expect("the gesture succeeds");

        let calls = podman.calls();
        assert_eq!(calls.len(), 7);
        // The ghost family is stopped and removed BEFORE any deposit.
        assert_eq!(
            calls[1],
            PodmanCall::ssh(&[
                "systemctl",
                "--user",
                "stop",
                "fadogen-ghostgate-pod.service"
            ])
        );
        assert_eq!(
            calls[2],
            PodmanCall::ssh(&[
                "rm",
                "-f",
                "~/.config/containers/systemd/'fadogen-ghostgate.pod'",
            ])
        );
        assert_eq!(
            calls[3],
            PodmanCall::ssh(&["systemctl", "--user", "daemon-reload"])
        );
        // The gesture then deposits its own rendering and starts it.
        assert!(matches!(&calls[4], PodmanCall::Ssh { stdin: Some(_), .. }));
        assert_eq!(
            calls[6],
            PodmanCall::ssh(&[
                "systemctl",
                "--user",
                "restart",
                "fadogen-ghostgate-pod.service",
            ])
        );
        // The copy now records the LIVING identity, switched on.
        assert!(
            projects::project_is_switched_on(
                &unit_paths.reference_dir,
                "ghostgate",
                &projects::volume_key(&alpha.id).unwrap(),
            )
            .unwrap()
        );
    }

    #[sqlx::test]
    async fn switch_project_off_redeposits_without_install_reloads_then_stops(pool: SqlitePool) {
        // Switching off: redeposit WITHOUT the [Install] section,
        // daemon-reload, stop. The generator drops its wants link at the
        // reload, so the Machine's next boot leaves the pod down.
        let (_unit_dir, unit_paths) = test_unit_paths();
        let alpha = create_project(&pool, "alpha", "8.4").await;
        claim_port(&pool, &alpha.id, 20777).await;
        std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
        std::fs::write(
            unit_paths.reference_dir.join("fadogen-alpha.pod"),
            format!(
                "# FadogenProject={}\n[Pod]\nPodName=fadogen-alpha\n\n[Install]\nWantedBy=default.target\n",
                projects::volume_key(&alpha.id).unwrap()
            ),
        )
        .unwrap();
        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // batched deposit of the pod and its member
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()); // stop fadogen-alpha-pod.service
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = RecordingProjectSteps::default();

        switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: Platform::MACOS_ARM64,
            },
            &alpha.id,
            ProjectTarget::Container(false),
            &mut steps,
        )
        .await
        .expect("the gesture succeeds");

        let calls = podman.calls();
        assert_eq!(calls.len(), 3);
        // Switching off runs nothing: no image check, no write probe.
        assert_eq!(
            steps.steps,
            vec![PStep::EnsureRuntime, PStep::StopTunnel, PStep::ApplyProxy]
        );
        assert_eq!(
            calls[1],
            PodmanCall::ssh(&["systemctl", "--user", "daemon-reload"])
        );
        assert_eq!(
            calls[2],
            PodmanCall::ssh(&["systemctl", "--user", "stop", "fadogen-alpha-pod.service"])
        );
        let reference =
            std::fs::read_to_string(unit_paths.reference_dir.join("fadogen-alpha.pod")).unwrap();
        assert!(!reference.contains("[Install]"));
        assert!(
            !projects::project_is_switched_on(
                &unit_paths.reference_dir,
                "alpha",
                &projects::volume_key(&alpha.id).unwrap(),
            )
            .unwrap()
        );
        // A stopped pod always starts from the deposited files: applied.
        assert!(
            unit_paths
                .reference_dir
                .join("fadogen-alpha.applied")
                .is_file()
        );
    }

    #[sqlx::test]
    async fn switch_project_off_works_from_the_deposited_copy_when_the_tree_is_gone(
        pool: SqlitePool,
    ) {
        // A switched-on project whose directory was removed cannot be
        // resolved (.env, probe), but leaving it impossible to switch off
        // would keep its pod running and coming back at every Machine boot
        // until the project is deleted (review of PR #63). Off operates
        // from the deposited identity alone: the reference copy is
        // redeposited with its [Install] section stripped, reloaded, and
        // the pod stopped.
        let (_unit_dir, unit_paths) = test_unit_paths();
        let ghosted = create_project(&pool, "ghosted", "8.4").await;
        claim_port(&pool, &ghosted.id, 20777).await;
        std::fs::remove_dir_all(&ghosted.path).unwrap();
        std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
        std::fs::write(
            unit_paths.reference_dir.join("fadogen-ghosted.pod"),
            "[Pod]\nPodName=fadogen-ghosted\nPublishPort=127.0.0.1:20777:8080\n\n[Install]\nWantedBy=default.target\n",
        )
        .unwrap();
        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // redeposit fadogen-ghosted.pod (stripped)
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()); // stop fadogen-ghosted-pod.service
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = RecordingProjectSteps::default();

        switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: Platform::MACOS_ARM64,
            },
            &ghosted.id,
            ProjectTarget::Container(false),
            &mut steps,
        )
        .await
        .expect("the degraded off succeeds");

        let calls = podman.calls();
        assert_eq!(calls.len(), 3);
        // The stripped rendering travels on stdin: the deposited identity,
        // its [Install] section gone.
        let expected = "[Pod]\nPodName=fadogen-ghosted\nPublishPort=127.0.0.1:20777:8080\n";
        assert_eq!(calls[0], raw_deposit_call("fadogen-ghosted.pod", expected));
        assert_eq!(
            calls[1],
            PodmanCall::ssh(&["systemctl", "--user", "daemon-reload"])
        );
        assert_eq!(
            calls[2],
            PodmanCall::ssh(&["systemctl", "--user", "stop", "fadogen-ghosted-pod.service"])
        );
        assert_eq!(steps.steps, vec![PStep::EnsureRuntime, PStep::ApplyProxy]);
        let reference =
            std::fs::read_to_string(unit_paths.reference_dir.join("fadogen-ghosted.pod")).unwrap();
        assert_eq!(reference, expected);
        assert!(
            !projects::project_is_switched_on(
                &unit_paths.reference_dir,
                "ghosted",
                &projects::volume_key(&ghosted.id).unwrap(),
            )
            .unwrap()
        );
    }

    #[sqlx::test]
    async fn switch_project_removes_the_stale_member_units_before_the_redeposit(pool: SqlitePool) {
        // The .env dropped its database between gestures: the deposited
        // member files must be stopped and removed before the pod starts
        // again, exactly like the mode switch and the startup rollout do,
        // or the dropped database would come back with the pod (review of
        // PR #63).
        let (_unit_dir, unit_paths) = test_unit_paths();
        let alpha = create_project(&pool, "stalemember", "8.4").await;
        claim_port(&pool, &alpha.id, 20777).await;
        let key = projects::volume_key(&alpha.id).expect("usable project id");
        let volume_file = format!("fadogen-stalemember-{key}-mariadb11-data.volume");
        std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
        // A stale member implies an earlier successful deposit, which
        // always landed the identity-bearing pod copy too: without it the
        // family reads as an identity-less residue and is swept instead
        // (review of PR #63).
        std::fs::write(
            unit_paths.reference_dir.join("fadogen-stalemember.pod"),
            format!("# FadogenProject={key}\n[Pod]\nPodName=fadogen-stalemember\n"),
        )
        .unwrap();
        std::fs::write(unit_paths.reference_dir.join(&volume_file), "[Volume]\n").unwrap();
        std::fs::write(
            unit_paths
                .reference_dir
                .join("fadogen-stalemember-db.container"),
            "[Container]\n",
        )
        .unwrap();
        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // image exists php: present
            .ssh_output(ok_ssh()) // stop the stale members
            .ssh_output(ok_ssh()) // rm their deposited files
            .ssh_output(ok_ssh()) // daemon-reload after the removal
            .ssh_output(ok_ssh()) // batched deposit of the pod and its member
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()); // restart fadogen-stalemember-pod.service
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = RecordingProjectSteps::default();

        switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: Platform::MACOS_ARM64,
            },
            &alpha.id,
            ProjectTarget::Container(true),
            &mut steps,
        )
        .await
        .expect("the gesture succeeds");

        let calls = podman.calls();
        assert_eq!(calls.len(), 7);
        assert_eq!(
            calls[1],
            PodmanCall::ssh(&[
                "systemctl",
                "--user",
                "stop",
                "fadogen-stalemember-db.service",
                &format!("fadogen-stalemember-{key}-mariadb11-data-volume.service"),
            ])
        );
        assert_eq!(
            calls[2],
            PodmanCall::ssh(&[
                "rm",
                "-f",
                &format!("{}/'{volume_file}'", units::QUADLET_DIR),
                &format!("{}/'fadogen-stalemember-db.container'", units::QUADLET_DIR),
            ])
        );
        // The stale reference copies are gone and nothing redeposited them.
        assert!(!unit_paths.reference_dir.join(&volume_file).exists());
        assert!(
            !unit_paths
                .reference_dir
                .join("fadogen-stalemember-db.container")
                .exists()
        );
    }

    #[sqlx::test]
    async fn switch_project_off_falls_back_when_the_spec_cannot_resolve(pool: SqlitePool) {
        // The tree is not the only way a spec refuses to resolve: an
        // unreadable .env (or a PHP version without image) must not pin a
        // running pod on either, off falls back to the deposited identity
        // on ANY resolution failure (review of PR #63).
        let (_unit_dir, unit_paths) = test_unit_paths();
        let envless = create_project(&pool, "envbroken-off", "8.4").await;
        claim_port(&pool, &envless.id, 20777).await;
        // A directory under the .env name: readable as a path, not a file.
        let env = std::path::Path::new(&envless.path).join(".env");
        let _ = std::fs::remove_file(&env);
        std::fs::create_dir_all(&env).unwrap();
        std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
        std::fs::write(
            unit_paths.reference_dir.join("fadogen-envbroken-off.pod"),
            "[Pod]\nPodName=fadogen-envbroken-off\n\n[Install]\nWantedBy=default.target\n",
        )
        .unwrap();
        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // redeposit fadogen-envbroken-off.pod (stripped)
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()); // stop fadogen-envbroken-off-pod.service
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = RecordingProjectSteps::default();

        switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: Platform::MACOS_ARM64,
            },
            &envless.id,
            ProjectTarget::Container(false),
            &mut steps,
        )
        .await
        .expect("the degraded off succeeds");

        assert_eq!(
            podman.calls().last(),
            Some(&PodmanCall::ssh(&[
                "systemctl",
                "--user",
                "stop",
                "fadogen-envbroken-off-pod.service",
            ]))
        );
        let reference =
            std::fs::read_to_string(unit_paths.reference_dir.join("fadogen-envbroken-off.pod"))
                .unwrap();
        assert!(!reference.contains("[Install]"));
    }

    #[sqlx::test]
    async fn a_degraded_off_without_a_copy_blind_removes_the_identity(pool: SqlitePool) {
        // No reference copy is NOT proof that nothing was deposited: a
        // first ON deposit can have landed remote Quadlets and lost the
        // Machine before any copy. The degraded OFF runs the
        // identity-derived blind removal, tolerant stop, rm of every
        // catalog shape, daemon-reload, so the remote ON pod cannot keep
        // running or return at Machine boot (review of PR #63). Only the
        // proxy is re-reconciled afterwards.
        let (_unit_dir, unit_paths) = test_unit_paths();
        let ghost = create_project(&pool, "ghosted-noop", "8.4").await;
        std::fs::remove_dir_all(&ghost.path).unwrap();
        let podman = ScriptedPodman::new()
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(5),
                ..Default::default()
            }) // stop of the pod service: not loaded, tolerated
            .ssh_output(ok_ssh()) // rm -f of every catalog shape
            .ssh_output(ok_ssh()); // daemon-reload
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = RecordingProjectSteps::default();

        switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: Platform::MACOS_ARM64,
            },
            &ghost.id,
            ProjectTarget::Container(false),
            &mut steps,
        )
        .await
        .expect("the degraded off succeeds");

        let calls = podman.calls();
        assert_eq!(calls.len(), 3);
        assert_eq!(
            calls[0],
            PodmanCall::ssh(&[
                "systemctl",
                "--user",
                "stop",
                "fadogen-ghosted-noop-pod.service",
            ])
        );
        assert!(matches!(&calls[1], PodmanCall::Ssh { command, .. } if command[0] == "rm"));
        assert_eq!(
            calls[2],
            PodmanCall::ssh(&["systemctl", "--user", "daemon-reload"])
        );
        assert_eq!(steps.steps, vec![PStep::EnsureRuntime, PStep::ApplyProxy]);
    }

    #[sqlx::test]
    async fn a_degraded_off_repins_on_and_never_stops_when_the_redeposit_fails(pool: SqlitePool) {
        // The degraded OFF's redeposit failed: whether the remote kept the
        // ON rendering or took OFF without the copy advancing, stopping
        // would leave the recorded ON state routing the proxy to a stopped
        // pod, and a later startup would redeposit ON without a start. The
        // remote file is re-pinned to the surviving ON copy and nothing is
        // stopped: state stays ON everywhere, the failure surfaces (review
        // of PR #63).
        let (_unit_dir, unit_paths) = test_unit_paths();
        let ghost = create_project(&pool, "ghosted-fail", "8.4").await;
        claim_port(&pool, &ghost.id, 20777).await;
        std::fs::remove_dir_all(&ghost.path).unwrap();
        std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
        let deposited =
            "[Pod]\nPodName=fadogen-ghosted-fail\n\n[Install]\nWantedBy=default.target\n";
        std::fs::write(
            unit_paths.reference_dir.join("fadogen-ghosted-fail.pod"),
            deposited,
        )
        .unwrap();
        let podman = ScriptedPodman::new()
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(1),
                stderr: "disk full".into(),
                ..Default::default()
            }) // redeposit of the stripped OFF rendering fails
            .ssh_output(ok_ssh()) // re-pin: redeposit the surviving ON copy
            .ssh_output(ok_ssh()); // re-pin: daemon-reload
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = RecordingProjectSteps::default();

        let err = switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: Platform::MACOS_ARM64,
            },
            &ghost.id,
            ProjectTarget::Container(false),
            &mut steps,
        )
        .await
        .expect_err("the failed redeposit surfaces");

        assert!(matches!(err, ServiceError::UnitFailed { .. }));
        let calls = podman.calls();
        assert_eq!(calls.len(), 3);
        assert!(calls.iter().all(|call| {
            !matches!(call, PodmanCall::Ssh { command, .. }
                if command.contains(&"stop".to_string()))
        }));
        assert_eq!(
            calls[1],
            raw_deposit_call("fadogen-ghosted-fail.pod", deposited)
        );
        // The copy did not advance: the desired state is still on.
        let reference =
            std::fs::read_to_string(unit_paths.reference_dir.join("fadogen-ghosted-fail.pod"))
                .unwrap();
        assert_eq!(reference, deposited);
    }

    #[sqlx::test]
    async fn switch_project_on_still_refuses_a_missing_tree(pool: SqlitePool) {
        // On needs the tree: the .env derivation and the write probe both
        // read it, and a pod bind-mounting a dead path would recreate the
        // directory through the mount.
        let (_unit_dir, unit_paths) = test_unit_paths();
        let treeless = create_project(&pool, "treeless-on", "8.4").await;
        std::fs::remove_dir_all(&treeless.path).unwrap();
        let podman = ScriptedPodman::new();
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = RecordingProjectSteps::default();

        let err = switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: Platform::MACOS_ARM64,
            },
            &treeless.id,
            ProjectTarget::Container(true),
            &mut steps,
        )
        .await
        .expect_err("a missing tree refuses switching on");

        assert!(matches!(err, ServiceError::InvalidInput(_)));
        assert!(podman.calls().is_empty());
        // The Engine and the Machine were made ready first; the resolution
        // then refused this project alone, before any mutation.
        assert_eq!(steps.steps, vec![PStep::EnsureRuntime]);
    }

    #[sqlx::test]
    async fn the_machine_is_made_ready_by_the_first_project_that_needs_it(pool: SqlitePool) {
        // The Engine and the Machine are assured on demand, by the gesture
        // that moves a project INTO the Container mode, never by the one
        // that takes it out, which must not create nor boot a VM to switch
        // a project away from it (ADR 0025).
        let (_unit_dir, unit_paths) = test_unit_paths();
        let alpha = create_project(&pool, "alpha", "8.4").await;
        claim_port(&pool, &alpha.id, 20777).await;
        let repo = crate::domain::projects::repository::SqliteProjectRepository::new(pool.clone());
        repo.set_mode(&alpha.id, DevMode::Native)
            .await
            .expect("the project starts native");
        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // image exists php: present
            .ssh_output(ok_ssh()) // batched deposit
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()); // restart the pod service
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = RecordingProjectSteps::default();
        let handles = ModeHandles {
            podman: &podman,
            unit_paths: &unit_paths,
            pool: &pool,
            emitter: &emitter,
            mode_switch_lock: &lock,
            platform: Platform::MACOS_ARM64,
        };

        switch_project(
            &handles,
            &alpha.id,
            ProjectTarget::Container(true),
            &mut steps,
        )
        .await
        .expect("the gesture succeeds");

        assert_eq!(steps.steps.first(), Some(&PStep::EnsureRuntime));
        assert_eq!(
            repo.get_by_id(&alpha.id).await.unwrap().mode,
            DevMode::Container,
            "the mode is persisted on the row, past every refusal"
        );

        // The way back: no runtime is ensured, the pod is switched off and
        // the project renders to the PHP-FPM of its version.
        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // batched deposit without [Install]
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()); // stop the pod service
        let handles = ModeHandles {
            podman: &podman,
            unit_paths: &unit_paths,
            pool: &pool,
            emitter: &emitter,
            mode_switch_lock: &lock,
            platform: Platform::MACOS_ARM64,
        };
        let mut steps = RecordingProjectSteps::default();
        switch_project(&handles, &alpha.id, ProjectTarget::Native, &mut steps)
            .await
            .expect("the gesture succeeds");

        assert!(
            !steps.steps.contains(&PStep::EnsureRuntime),
            "going native must never create nor boot a Machine: {:?}",
            steps.steps
        );
        assert_eq!(
            repo.get_by_id(&alpha.id).await.unwrap().mode,
            DevMode::Native
        );
    }

    /// Steps whose runtime assurance is the real Machine reconciliation, so
    /// the call journal of a whole gesture says what it asked of the Machine.
    struct MachineReconcilingSteps<'a> {
        podman: &'a ScriptedPodman,
        emitter: &'a EventEmitter,
        reference_dir: &'a std::path::Path,
    }

    impl ProjectSwitchSteps for MachineReconcilingSteps<'_> {
        async fn verify_serving(
            &mut self,
            _podman: &impl PodmanPort,
            _pod: &crate::domain::services::mode::projects::ProjectPod,
        ) -> Result<()> {
            Ok(())
        }

        async fn ensure_container_runtime(&mut self) -> Result<()> {
            machine::reconcile_for_switch(self.podman, self.emitter, Some(self.reference_dir)).await
        }

        async fn stop_project_tunnel(&mut self) {}

        async fn ensure_project_fpm(&mut self, _php_version: &str) -> Result<()> {
            Ok(())
        }

        async fn probe_project_write(
            &mut self,
            _pod: &crate::domain::services::mode::projects::ProjectPod,
        ) -> Result<()> {
            Ok(())
        }

        async fn apply_project_proxy(&mut self) -> Result<()> {
            Ok(())
        }
    }

    /// Moves a native project into the Container mode over `podman`, the
    /// Machine reconciled for real.
    async fn enter_the_container_mode(
        pool: SqlitePool,
        podman: &ScriptedPodman,
    ) -> (DevMode, bool) {
        let (_unit_dir, unit_paths) = test_unit_paths();
        let alpha = create_project(&pool, "alpha", "8.4").await;
        claim_port(&pool, &alpha.id, 20777).await;
        let repo = crate::domain::projects::repository::SqliteProjectRepository::new(pool.clone());
        repo.set_mode(&alpha.id, DevMode::Native)
            .await
            .expect("the project starts native");
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let handles = ModeHandles {
            podman,
            unit_paths: &unit_paths,
            pool: &pool,
            emitter: &emitter,
            mode_switch_lock: &lock,
            platform: Platform::MACOS_ARM64,
        };
        let mut steps = MachineReconcilingSteps {
            podman,
            emitter: &emitter,
            reference_dir: &unit_paths.reference_dir,
        };

        switch_project(
            &handles,
            &alpha.id,
            ProjectTarget::Container(true),
            &mut steps,
        )
        .await
        .expect("the gesture succeeds");

        (
            repo.get_by_id(&alpha.id).await.unwrap().mode,
            projects::machine_boot_pending(&unit_paths.reference_dir).unwrap(),
        )
    }

    fn machine_calls(podman: &ScriptedPodman) -> Vec<PodmanCall> {
        podman
            .calls()
            .into_iter()
            .filter(|call| {
                matches!(
                    call,
                    PodmanCall::ListMachines
                        | PodmanCall::InitDefaultMachine
                        | PodmanCall::StartDefaultMachine
                )
            })
            .collect()
    }

    #[sqlx::test]
    async fn entering_the_container_mode_on_a_local_host_asks_nothing_of_a_machine(
        pool: SqlitePool,
    ) {
        // No machine answer is scripted: any `podman machine` command of the
        // gesture would panic.
        let podman = ScriptedPodman::on(Channel::Local)
            .ssh_output(ok_ssh()) // image exists php: present
            .ssh_output(ok_ssh()) // batched deposit
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()); // restart the pod service

        let (mode, boot_pending) = enter_the_container_mode(pool, &podman).await;

        assert_eq!(mode, DevMode::Container);
        assert!(!boot_pending);
        assert!(machine_calls(&podman).is_empty());
    }

    #[sqlx::test]
    async fn entering_the_container_mode_on_a_machine_host_still_boots_it(pool: SqlitePool) {
        let podman = ScriptedPodman::new()
            .machines(vec![Machine {
                name: crate::infra::podman::DEFAULT_MACHINE_NAME.into(),
                running: false,
                starting: false,
            }])
            .start_result(Ok(()))
            .ssh_output(ok_ssh()) // image exists php: present
            .ssh_output(ok_ssh()) // batched deposit
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()); // restart the pod service

        let (mode, boot_pending) = enter_the_container_mode(pool, &podman).await;

        assert_eq!(mode, DevMode::Container);
        assert_eq!(
            machine_calls(&podman),
            vec![PodmanCall::ListMachines, PodmanCall::StartDefaultMachine]
        );
        // Still written before the boot and left for the launch that
        // follows: a gesture that settles does not consume it here.
        assert!(boot_pending);
    }

    #[sqlx::test]
    async fn a_native_gesture_whose_stop_fails_leaves_the_project_in_container_mode(
        pool: SqlitePool,
    ) {
        // The mode is the LAST thing the gesture writes. A stop that cannot
        // land leaves the project a container project, reverted to its
        // recorded ON state: the running pod, the copy and the Proxy local
        // agree, and the launch reconciliation still reaches it. A native
        // row with a running pod would be reachable by nothing, no
        // reconciliation resolves a native project (ADR 0025).
        let (_unit_dir, unit_paths) = test_unit_paths();
        let alpha = create_project(&pool, "stuck", "8.4").await;
        claim_port(&pool, &alpha.id, 20777).await;
        std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
        std::fs::write(
            unit_paths.reference_dir.join("fadogen-stuck.pod"),
            format!(
                "# FadogenProject={}\n[Pod]\nPodName=fadogen-stuck\n\n[Install]\nWantedBy=default.target\n",
                projects::volume_key(&alpha.id).unwrap()
            ),
        )
        .unwrap();
        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // batched deposit of the OFF rendering
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(1),
                stderr: "job canceled".into(),
                ..Default::default()
            }) // stop fadogen-stuck-pod.service fails
            .ssh_output(ok_ssh()) // revert: redeposit the ON rendering
            .ssh_output(ok_ssh()); // revert: daemon-reload
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = RecordingProjectSteps::default();

        switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: Platform::MACOS_ARM64,
            },
            &alpha.id,
            ProjectTarget::Native,
            &mut steps,
        )
        .await
        .expect_err("the failed stop surfaces");

        let repo = crate::domain::projects::repository::SqliteProjectRepository::new(pool.clone());
        assert_eq!(
            repo.get_by_id(&alpha.id).await.unwrap().mode,
            DevMode::Container,
            "the project stays where the reconciliation can still reach it"
        );
        assert!(
            repo.has_container_projects().await.unwrap(),
            "the launch still reconciles the Machine for it"
        );
        // The copy went back to ON, so the running pod and the record agree.
        let reference =
            std::fs::read_to_string(unit_paths.reference_dir.join("fadogen-stuck.pod")).unwrap();
        assert!(reference.contains("[Install]"));
        // No FPM was started for a project that never became native.
        assert!(
            !steps
                .steps
                .iter()
                .any(|step| matches!(step, PStep::EnsureFpm(_)))
        );
    }

    #[sqlx::test]
    async fn the_return_to_native_touches_no_native_service_but_its_own_fpm(pool: SqlitePool) {
        // No native service stops for a mode (ADR 0025): the way back only
        // switches the pod off, its deposited file and its volumes kept,
        // persists the mode, starts the PHP-FPM of the project's version if
        // it is not running, and points the Proxy local at it.
        let (_unit_dir, unit_paths) = test_unit_paths();
        let alpha = create_project(&pool, "alpha", "8.5").await;
        claim_port(&pool, &alpha.id, 20777).await;
        std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
        std::fs::write(
            unit_paths.reference_dir.join("fadogen-alpha.pod"),
            format!(
                "# FadogenProject={}\n[Pod]\nPodName=fadogen-alpha\n\n[Install]\nWantedBy=default.target\n",
                projects::volume_key(&alpha.id).unwrap()
            ),
        )
        .unwrap();
        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // batched deposit without [Install]
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()); // stop the pod service
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = RecordingProjectSteps::default();

        switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: Platform::MACOS_ARM64,
            },
            &alpha.id,
            ProjectTarget::Native,
            &mut steps,
        )
        .await
        .expect("the gesture succeeds");

        assert_eq!(
            steps.steps,
            vec![PStep::EnsureFpm("8.5".into()), PStep::ApplyProxy]
        );
        let calls = podman.calls();
        assert_eq!(
            calls.last(),
            Some(&PodmanCall::ssh(&[
                "systemctl",
                "--user",
                "stop",
                "fadogen-alpha-pod.service"
            ]))
        );
        // The pod's file stays deposited: coming back is a gesture that
        // switches it on again, not a redeposit from nothing (ADR 0025).
        let reference =
            std::fs::read_to_string(unit_paths.reference_dir.join("fadogen-alpha.pod")).unwrap();
        assert!(!reference.contains("[Install]"));
        assert!(
            !calls
                .iter()
                .any(|call| format!("{call:?}").contains("podman machine stop")),
            "the Machine is never stopped for a mode: {calls:?}"
        );
    }

    #[tokio::test]
    async fn an_entry_stops_the_native_octane_server_before_the_pod_starts() {
        // One server for one project (ADR 0028): the native Octane server
        // holds the project's code and its admin port, so it goes down
        // before the pod is deposited and started.
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        let project = create_project(&pool, "octane-entry", "8.4").await;
        claim_port(&pool, &project.id, 20777).await;
        let repo = crate::domain::projects::repository::SqliteProjectRepository::new(pool.clone());
        repo.set_mode(&project.id, DevMode::Native).await.unwrap();
        repo.set_octane(&project.id, true).await.unwrap();
        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // image exists php: present
            .ssh_output(ok_ssh()) // batched deposit
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()); // restart the pod service
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = RecordingProjectSteps {
            podman: Some(&podman),
            ..RecordingProjectSteps::default()
        };

        switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: Platform::MACOS_ARM64,
            },
            &project.id,
            ProjectTarget::Container(true),
            &mut steps,
        )
        .await
        .expect("the gesture succeeds");

        assert!(!steps.steps.contains(&PStep::StartNativeOctane));
        let stops = steps
            .steps
            .iter()
            .filter(|step| **step == PStep::StopNativeOctane)
            .count();
        assert_eq!(stops, 1, "{:?}", steps.steps);
        let calls = podman.calls();
        let restart = calls
            .iter()
            .position(|call| format!("{call:?}").contains("restart"))
            .expect("the pod is started");
        assert_eq!(steps.calls_at_native_octane.len(), 1);
        assert!(
            steps.calls_at_native_octane[0] <= restart,
            "the native server stopped after the pod started: {calls:?}"
        );
    }

    /// A Container-mode project with Octane `octane` coming back to Native,
    /// its pod deposited ON: the steps and the Podman calls made when the
    /// native Octane server moved.
    async fn octane_return(octane: bool) -> (Vec<PStep>, Vec<usize>, Vec<PodmanCall>) {
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        let project = create_project(&pool, "octane-return", "8.5").await;
        claim_port(&pool, &project.id, 20777).await;
        crate::domain::projects::repository::SqliteProjectRepository::new(pool.clone())
            .set_octane(&project.id, octane)
            .await
            .unwrap();
        std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
        std::fs::write(
            unit_paths.reference_dir.join("fadogen-octane-return.pod"),
            format!(
                "# FadogenProject={}\n[Pod]\nPodName=fadogen-octane-return\n\n[Install]\nWantedBy=default.target\n",
                projects::volume_key(&project.id).unwrap()
            ),
        )
        .unwrap();
        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // batched deposit without [Install]
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()); // stop the pod service
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = RecordingProjectSteps {
            podman: Some(&podman),
            ..RecordingProjectSteps::default()
        };

        switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: Platform::MACOS_ARM64,
            },
            &project.id,
            ProjectTarget::Native,
            &mut steps,
        )
        .await
        .expect("the gesture succeeds");

        (steps.steps, steps.calls_at_native_octane, podman.calls())
    }

    #[tokio::test]
    async fn a_return_starts_the_native_octane_server_once_the_pod_is_off() {
        // The pod's server holds the project until its stop lands: the
        // native one starts after it, then the proxy renders the project to
        // the native server (ADR 0028).
        let (steps, moved_at, calls) = octane_return(true).await;

        assert_eq!(
            steps,
            vec![
                PStep::EnsureFpm("8.5".into()),
                PStep::StartNativeOctane,
                PStep::ApplyProxy
            ]
        );
        assert_eq!(moved_at, vec![calls.len()]);
        assert_eq!(
            calls.last(),
            Some(&PodmanCall::ssh(&[
                "systemctl",
                "--user",
                "stop",
                "fadogen-octane-return-pod.service"
            ]))
        );
    }

    #[tokio::test]
    async fn a_return_without_octane_starts_no_native_server() {
        let (steps, moved_at, _) = octane_return(false).await;

        assert_eq!(
            steps,
            vec![PStep::EnsureFpm("8.5".into()), PStep::ApplyProxy]
        );
        assert!(moved_at.is_empty());
    }

    /// The purge failure a test hands the gesture.
    fn purge_refused() -> ServiceError {
        ServiceError::PathCachesNotPurged {
            path: "bootstrap/cache/config.php".into(),
            detail: "Permission denied".into(),
        }
    }

    /// A project going from Native into the Container mode on `platform`,
    /// the Podman calls of a pod with no member scripted, the purge failing
    /// when `purge_failure` says so.
    async fn enter_on(
        name: &str,
        platform: Platform,
        purge_failure: Option<ServiceError>,
    ) -> (
        Result<ProjectSwitch>,
        Vec<PStep>,
        Option<(DevMode, Option<usize>)>,
        DevMode,
        crate::domain::projects::Project,
        usize,
    ) {
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        let project = create_project(&pool, name, "8.4").await;
        claim_port(&pool, &project.id, 20777).await;
        let repo = crate::domain::projects::repository::SqliteProjectRepository::new(pool.clone());
        repo.set_mode(&project.id, DevMode::Native).await.unwrap();
        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // image exists php: present
            .ssh_output(ok_ssh()) // batched deposit
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()); // restart the pod service
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = RecordingProjectSteps {
            podman: Some(&podman),
            purge_failure,
            mode_read_at_purge: Some((&pool, project.id.clone())),
            ..RecordingProjectSteps::default()
        };

        let outcome = switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform,
            },
            &project.id,
            ProjectTarget::Container(true),
            &mut steps,
        )
        .await;

        let mode = repo.get_by_id(&project.id).await.unwrap().mode;
        (
            outcome,
            steps.steps,
            steps.seen_at_purge,
            mode,
            project,
            podman.calls().len(),
        )
    }

    /// A Container-mode project coming back to Native on `platform`, its
    /// pod deposited ON, the purge failing when `purge_failure` says so.
    async fn return_on(
        name: &str,
        platform: Platform,
        purge_failure: Option<ServiceError>,
    ) -> (
        Result<ProjectSwitch>,
        Vec<PStep>,
        Option<(DevMode, Option<usize>)>,
        DevMode,
        crate::domain::projects::Project,
        String,
    ) {
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        let project = create_project(&pool, name, "8.5").await;
        claim_port(&pool, &project.id, 20777).await;
        std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
        std::fs::write(
            unit_paths.reference_dir.join(format!("fadogen-{name}.pod")),
            format!(
                "# FadogenProject={}\n[Pod]\nPodName=fadogen-{name}\n\n[Install]\nWantedBy=default.target\n",
                projects::volume_key(&project.id).unwrap()
            ),
        )
        .unwrap();
        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // batched deposit without [Install]
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()); // stop the pod service
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = RecordingProjectSteps {
            podman: Some(&podman),
            purge_failure,
            mode_read_at_purge: Some((&pool, project.id.clone())),
            ..RecordingProjectSteps::default()
        };

        let outcome = switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform,
            },
            &project.id,
            ProjectTarget::Native,
            &mut steps,
        )
        .await;

        let mode = crate::domain::projects::repository::SqliteProjectRepository::new(pool.clone())
            .get_by_id(&project.id)
            .await
            .unwrap()
            .mode;
        let reference =
            std::fs::read_to_string(unit_paths.reference_dir.join(format!("fadogen-{name}.pod")))
                .unwrap();
        (
            outcome,
            steps.steps,
            steps.seen_at_purge,
            mode,
            project,
            reference,
        )
    }

    #[tokio::test]
    async fn a_translated_naming_purges_the_entry_before_its_mode_and_its_deposit() {
        // Under WSL the pod names the tree `/mnt/d/…`: a cache compiled
        // natively names paths the pod does not have (ADR 0014). The purge
        // runs once every refusal is behind, and before anything moves:
        // the project is still native and only the image check has run.
        let (outcome, steps, seen, mode, project, _) =
            enter_on("purged-entry", WINDOWS_X64, None).await;

        outcome.expect("the gesture succeeds");
        assert_eq!(
            steps,
            vec![
                PStep::EnsureRuntime,
                PStep::Probe("purged-entry".into()),
                PStep::PurgePathCaches(project.path.clone().into()),
                PStep::StopTunnel,
                PStep::StopNativeOctane,
                PStep::VerifyServing("purged-entry".into()),
                PStep::ApplyProxy,
            ]
        );
        assert_eq!(seen, Some((DevMode::Native, Some(1))));
        assert_eq!(mode, DevMode::Container);
    }

    #[tokio::test]
    async fn a_purge_that_fails_refuses_the_entry_and_moves_nothing() {
        let (outcome, steps, _, mode, _, calls) =
            enter_on("refused-entry", WINDOWS_X64, Some(purge_refused())).await;

        assert!(
            matches!(outcome, Err(ServiceError::PathCachesNotPurged { .. })),
            "{outcome:?}"
        );
        assert_eq!(mode, DevMode::Native, "the project keeps its mode");
        assert_eq!(calls, 1, "nothing was deposited past the image check");
        assert!(!steps.contains(&PStep::StopTunnel));
        assert!(!steps.contains(&PStep::ApplyProxy));
    }

    #[tokio::test]
    async fn a_translated_naming_purges_the_return_once_the_pod_is_stopped() {
        // The pod is verifiably off and the project still a container
        // project: nothing writes a cache any more, and the native side
        // does not serve it yet.
        let (outcome, steps, seen, mode, project, _) =
            return_on("purged-return", WINDOWS_X64, None).await;

        outcome.expect("the gesture succeeds");
        assert_eq!(
            steps,
            vec![
                PStep::PurgePathCaches(project.path.clone().into()),
                PStep::EnsureFpm("8.5".into()),
                PStep::ApplyProxy,
            ]
        );
        assert_eq!(seen, Some((DevMode::Container, Some(3))));
        assert_eq!(mode, DevMode::Native);
    }

    #[tokio::test]
    async fn a_purge_that_fails_on_the_return_leaves_a_container_project_switched_off() {
        // One of the three states of ADR 0025, whole: the row says
        // Container, the copy says OFF, the pod is stopped and the proxy
        // renders the 404 page. The next native gesture purges again.
        let (outcome, steps, _, mode, _, reference) =
            return_on("refused-return", WINDOWS_X64, Some(purge_refused())).await;

        assert!(
            matches!(outcome, Err(ServiceError::PathCachesNotPurged { .. })),
            "{outcome:?}"
        );
        assert_eq!(mode, DevMode::Container);
        assert!(!reference.contains("[Install]"));
        assert_eq!(
            steps,
            vec![
                PStep::PurgePathCaches(
                    std::env::temp_dir()
                        .join("fadogen-mode-tests")
                        .join("refused-return")
                ),
                PStep::ApplyProxy,
            ]
        );
    }

    #[tokio::test]
    async fn the_path_identity_purges_in_neither_direction() {
        for platform in [Platform::MACOS_ARM64, LINUX_X64] {
            let (outcome, steps, ..) = enter_on("identity-entry", platform, None).await;
            outcome.expect("the entry succeeds");
            assert!(
                !steps
                    .iter()
                    .any(|step| matches!(step, PStep::PurgePathCaches(_))),
                "{platform:?}: {steps:?}"
            );
            let (outcome, steps, ..) = return_on("identity-return", platform, None).await;
            outcome.expect("the return succeeds");
            assert!(
                !steps
                    .iter()
                    .any(|step| matches!(step, PStep::PurgePathCaches(_))),
                "{platform:?}: {steps:?}"
            );
        }
    }

    #[sqlx::test]
    async fn a_birth_under_a_translated_naming_purges_what_its_generation_compiled(
        pool: SqlitePool,
    ) {
        // The generation ran on the host: Symfony's skeleton clears, and so
        // compiles, its cache there. The row is born Container already.
        let (_unit_dir, unit_paths) = test_unit_paths();
        let project = create_project(&pool, "purged-birth", "8.4").await;
        claim_port(&pool, &project.id, 20777).await;
        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // image exists php: present
            .ssh_output(ok_ssh()) // batched deposit
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()); // restart the pod service
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = RecordingProjectSteps {
            podman: Some(&podman),
            mode_read_at_purge: Some((&pool, project.id.clone())),
            ..RecordingProjectSteps::default()
        };

        switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: WINDOWS_X64,
            },
            &project.id,
            ProjectTarget::at_birth(DevMode::Container, None, NativeBuilds::all_served())
                .expect("a birth gesture"),
            &mut steps,
        )
        .await
        .expect("the birth gesture succeeds");

        assert!(
            steps
                .steps
                .contains(&PStep::PurgePathCaches(project.path.clone().into())),
            "{:?}",
            steps.steps
        );
        assert_eq!(steps.seen_at_purge, Some((DevMode::Container, Some(1))));
    }

    #[sqlx::test]
    async fn switching_on_a_project_already_in_the_container_mode_purges_nothing(pool: SqlitePool) {
        // Switched off, the project was served by nothing: no side compiled
        // anything the pod would not read as its own.
        let (_unit_dir, unit_paths) = test_unit_paths();
        let project = create_project(&pool, "already-in", "8.4").await;
        claim_port(&pool, &project.id, 20777).await;
        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // image exists php: present
            .ssh_output(ok_ssh()) // batched deposit
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()); // restart the pod service
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = RecordingProjectSteps::default();

        switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: WINDOWS_X64,
            },
            &project.id,
            ProjectTarget::Container(true),
            &mut steps,
        )
        .await
        .expect("the gesture succeeds");

        assert!(
            !steps
                .steps
                .iter()
                .any(|step| matches!(step, PStep::PurgePathCaches(_))),
            "{:?}",
            steps.steps
        );
    }

    #[sqlx::test]
    async fn a_native_gesture_on_a_native_project_purges_nothing(pool: SqlitePool) {
        // No pod served it: what its tree holds, the host side compiled.
        let (_unit_dir, unit_paths) = test_unit_paths();
        let project = create_project(&pool, "native-stays", "8.5").await;
        claim_port(&pool, &project.id, 20777).await;
        crate::domain::projects::repository::SqliteProjectRepository::new(pool.clone())
            .set_mode(&project.id, DevMode::Native)
            .await
            .unwrap();
        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // batched deposit without [Install]
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()); // stop the pod service
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = RecordingProjectSteps::default();

        switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: WINDOWS_X64,
            },
            &project.id,
            ProjectTarget::Native,
            &mut steps,
        )
        .await
        .expect("the gesture succeeds");

        assert_eq!(
            steps.steps,
            vec![PStep::EnsureFpm("8.5".into()), PStep::ApplyProxy]
        );
    }

    #[tokio::test]
    async fn the_degraded_return_purges_before_its_mode_too() {
        // A spec that cannot resolve still switches off from the deposited
        // identity, and the project still becomes native there: the purge
        // holds that mode back the same way.
        for purge_failure in [None, Some(purge_refused())] {
            let (_dir, pool) = test_pool().await;
            let (_unit_dir, unit_paths) = test_unit_paths();
            let project = create_project(&pool, "degraded-return", "8.5").await;
            claim_port(&pool, &project.id, 20777).await;
            let env = std::path::Path::new(&project.path).join(".env");
            let _ = std::fs::remove_file(&env);
            std::fs::create_dir_all(&env).unwrap();
            std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
            std::fs::write(
                unit_paths.reference_dir.join("fadogen-degraded-return.pod"),
                "[Pod]\nPodName=fadogen-degraded-return\n\n[Install]\nWantedBy=default.target\n",
            )
            .unwrap();
            let podman = ScriptedPodman::new()
                .ssh_output(ok_ssh()) // redeposit, stripped
                .ssh_output(ok_ssh()) // daemon-reload
                .ssh_output(ok_ssh()); // stop the pod service
            let (emitter, _events) = recording_emitter();
            let lock = tokio::sync::Mutex::new(());
            let fails = purge_failure.is_some();
            let mut steps = RecordingProjectSteps {
                podman: Some(&podman),
                purge_failure,
                mode_read_at_purge: Some((&pool, project.id.clone())),
                ..RecordingProjectSteps::default()
            };

            let outcome = switch_project(
                &ModeHandles {
                    podman: &podman,
                    unit_paths: &unit_paths,
                    pool: &pool,
                    emitter: &emitter,
                    mode_switch_lock: &lock,
                    platform: WINDOWS_X64,
                },
                &project.id,
                ProjectTarget::Native,
                &mut steps,
            )
            .await;
            std::fs::remove_dir(&env).unwrap();

            let mode =
                crate::domain::projects::repository::SqliteProjectRepository::new(pool.clone())
                    .get_by_id(&project.id)
                    .await
                    .unwrap()
                    .mode;
            assert_eq!(steps.seen_at_purge, Some((DevMode::Container, Some(3))));
            if fails {
                assert!(
                    matches!(outcome, Err(ServiceError::PathCachesNotPurged { .. })),
                    "{outcome:?}"
                );
                assert_eq!(mode, DevMode::Container);
                assert_eq!(
                    steps.steps,
                    vec![
                        PStep::PurgePathCaches(project.path.clone().into()),
                        PStep::ApplyProxy
                    ]
                );
            } else {
                outcome.expect("the degraded return succeeds");
                assert_eq!(mode, DevMode::Native);
                assert_eq!(
                    steps.steps,
                    vec![
                        PStep::PurgePathCaches(project.path.clone().into()),
                        PStep::EnsureFpm("8.5".into()),
                        PStep::ApplyProxy,
                    ]
                );
            }
        }
    }

    /// A project whose `.env` points at a MariaDB on `port`, with a native
    /// instance of `major` installed there: the pair ADR 0025 calls the
    /// project's native instance.
    ///
    /// Its tree is its own, unlike [`existing_project_path`]: that one is
    /// shared by name and outlives the run, so an `.env` left in it would
    /// give every other test of that name a database member.
    async fn project_with_a_native_mariadb(
        pool: &SqlitePool,
        name: &str,
        major: &str,
        port: u16,
    ) -> crate::domain::projects::Project {
        project_with_a_native_database(
            pool,
            name,
            "mariadb",
            crate::domain::services::datastore::model::ServiceType::MariaDB,
            major,
            port,
        )
        .await
    }

    /// The same project on a native PostgreSQL.
    async fn project_with_a_native_postgresql(
        pool: &SqlitePool,
        name: &str,
        major: &str,
        port: u16,
    ) -> crate::domain::projects::Project {
        project_with_a_native_database(
            pool,
            name,
            "pgsql",
            crate::domain::services::datastore::model::ServiceType::PostgreSQL,
            major,
            port,
        )
        .await
    }

    async fn project_with_a_native_database(
        pool: &SqlitePool,
        name: &str,
        connection: &str,
        service_type: crate::domain::services::datastore::model::ServiceType,
        major: &str,
        port: u16,
    ) -> crate::domain::projects::Project {
        let path = std::env::temp_dir()
            .join("fadogen-mode-tests")
            .join(format!("{name}-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(
            path.join(".env"),
            format!(
                "DB_CONNECTION={connection}\nDB_HOST=127.0.0.1\nDB_PORT={port}\nDB_DATABASE={name}\n\
                 DB_USERNAME={name}\nDB_PASSWORD=secret\n"
            ),
        )
        .unwrap();
        let project =
            crate::domain::projects::repository::SqliteProjectRepository::new(pool.clone())
                .create(
                    crate::domain::projects::model::CreateProjectRequest {
                        name: name.to_string(),
                        path: path.to_string_lossy().into_owned(),
                        watched_directory_id: None,
                        mode: DevMode::Native,
                        container_born_on: false,
                        octane: false,
                    },
                    &format!("https://{name}.dev.localhost"),
                    "8.4",
                )
                .await
                .expect("create project");
        crate::domain::services::datastore::repository::register_service(
            pool,
            &crate::domain::services::datastore::model::ServiceVersion::new(
                service_type,
                major,
                "0.0.0",
                "sha",
                port,
            ),
        )
        .await
        .unwrap();
        project
    }

    /// Brings a project with a native MariaDB into the Container mode over
    /// `channel` on `platform`, and returns the two scripts of its copy:
    /// the save of the member, then the load of the native data.
    async fn copy_scripts_of_entering(
        pool: SqlitePool,
        channel: Channel,
        platform: Platform,
    ) -> Vec<String> {
        let (_unit_dir, unit_paths) = test_unit_paths();
        let alpha = project_with_a_native_mariadb(&pool, "copied", "12", 3306).await;
        claim_port(&pool, &alpha.id, 20777).await;
        let podman = ScriptedPodman::on(channel)
            .ssh_output(ok_ssh()) // image exists php
            .ssh_output(ok_ssh()) // image exists mariadb
            .ssh_output(ok_ssh()) // batched deposit
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()) // restart the pod service
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(0),
                stdout: "active\n".into(),
                stderr: String::new(),
            }) // is-active for the identity reconciliation
            .ssh_output(ok_ssh()) // the identity SQL
            .ssh_output(volumes_created(&alpha.id, "copied", &["mariadb12"])) // the volume the copy will land in is witnessed
            .ssh_output(active()) // the copy reads the member it runs in
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(0),
                stdout: "H4sIAAAAAAAAA+3BMQ==\n".into(),
                stderr: String::new(),
            }) // the member is saved
            .ssh_output(ok_ssh()); // the native data is loaded into it
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = RecordingProjectSteps::default();

        switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform,
            },
            &alpha.id,
            ProjectTarget::Container(true),
            &mut steps,
        )
        .await
        .expect("the gesture succeeds");

        let calls = podman.calls();
        // The read of the member the copy runs in precedes its scripts.
        assert_eq!(calls.len(), 11, "{calls:?}");
        calls[9..]
            .iter()
            .map(|call| match call {
                PodmanCall::Ssh {
                    command,
                    stdin: Some(stdin),
                } => {
                    assert_eq!(
                        command[..4],
                        ["podman", "exec", "-i", "'fadogen-copied-db'"]
                    );
                    String::from_utf8(stdin.clone()).unwrap()
                }
                other => panic!("expected a copy script, got {other:?}"),
            })
            .collect()
    }

    #[sqlx::test]
    async fn entering_the_container_mode_copies_the_project_data_into_its_member(pool: SqlitePool) {
        // The data follows the project (ADR 0025): once the member is
        // active and its identity reconciled, the native instance is dumped
        // into it, the member saved first, the native side only read.
        let scripts = copy_scripts_of_entering(pool, Channel::Machine, Platform::MACOS_ARM64).await;

        assert!(scripts[0].contains("mariadb-dump"));
        assert!(scripts[1].contains("DROP DATABASE IF EXISTS `copied`"));
        assert_eq!(
            script_var(&scripts[1], "GATEWAY").as_deref(),
            Some("host.containers.internal")
        );
    }

    #[sqlx::test]
    async fn the_copy_of_a_linux_host_reaches_the_native_side_through_the_pasta_gateway(
        pool: SqlitePool,
    ) {
        // On a rootless Linux host `host.containers.internal` leads to the
        // external address, which refuses the loopback services: the copy
        // reads the native instance on the pod's own pasta mapping.
        let scripts = copy_scripts_of_entering(pool, Channel::Local, LINUX_X64).await;

        assert_eq!(
            script_var(&scripts[1], "GATEWAY").as_deref(),
            Some("169.254.1.3"),
            "{}",
            scripts[1]
        );
        assert!(!scripts[1].contains("host.containers.internal"));
    }

    /// Gives a project's tree the schema dump `schema:dump` writes for its
    /// `mariadb` connection.
    fn dump_schema(project: &crate::domain::projects::Project) {
        let schema = std::path::Path::new(&project.path).join("database/schema");
        std::fs::create_dir_all(&schema).unwrap();
        std::fs::write(
            schema.join("mariadb-schema.sql"),
            "CREATE TABLE users (id INT);\n",
        )
        .unwrap();
    }

    /// The script of one call, when it is a script pushed into the
    /// project's database member.
    fn member_script(call: &PodmanCall, container: &str) -> Option<String> {
        match call {
            PodmanCall::Ssh {
                command,
                stdin: Some(stdin),
            } if command.len() > 4 && command[..4] == ["podman", "exec", "-i", container] => {
                Some(String::from_utf8(stdin.clone()).unwrap())
            }
            _ => None,
        }
    }

    #[sqlx::test]
    async fn a_garage_member_that_fails_to_initialize_holds_no_copy_back(pool: SqlitePool) {
        // The copy needs the identity of the database member and nothing of
        // the Garage member: a member whose initialization fails still lets
        // the project's data in, and only withholds the marker, so the next
        // gesture or launch comes back to it (issue #496).
        let (_unit_dir, unit_paths) = test_unit_paths();
        let project = project_with_a_native_mariadb(&pool, "stocked", "12", 3306).await;
        let env = std::path::Path::new(&project.path).join(".env");
        let mut contents = std::fs::read_to_string(&env).unwrap();
        contents.push_str(&format!(
            "AWS_ENDPOINT=http://127.0.0.1:3900\nAWS_BUCKET=stocked\nAWS_ACCESS_KEY_ID={}\n",
            crate::domain::services::garage::model::GARAGE_ACCESS_KEY_ID
        ));
        std::fs::write(&env, contents).unwrap();
        claim_port(&pool, &project.id, 20779).await;
        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // image exists php
            .ssh_output(ok_ssh()) // image exists mariadb
            .ssh_output(ok_ssh()) // image exists garage
            .ssh_output(ok_ssh()) // the Garage configuration, through tee
            .ssh_output(ok_ssh()) // batched deposit
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()) // restart the pod service
            .ssh_output(active()) // is-active for the identity reconciliation
            .ssh_output(ok_ssh()) // the identity SQL
            .ssh_output(volumes_created(&project.id, "stocked", &["mariadb12"])) // the volume the copy will land in is witnessed
            .ssh_output(active()) // the copy reads the member it runs in
            .ssh_output(saved()) // the member is saved
            .ssh_output(ok_ssh()) // the native data is loaded into it
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(3),
                stdout: "failed\n".into(),
                stderr: String::new(),
            }); // the Garage member failed before its initialization
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = RecordingProjectSteps {
            native_builds: Some(NativeBuilds {
                garage: false,
                ..NativeBuilds::all_served()
            }),
            ..RecordingProjectSteps::default()
        };

        let failure = switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: Platform::MACOS_ARM64,
            },
            &project.id,
            ProjectTarget::Container(true),
            &mut steps,
        )
        .await
        .expect_err("the failure of the Garage member surfaces");

        assert!(
            failure
                .to_string()
                .contains("Garage member failed before initialization"),
            "{failure}"
        );
        let calls = podman.calls();
        assert_eq!(calls.len(), 14);
        let scripts: Vec<String> = calls
            .iter()
            .filter_map(|call| member_script(call, "'fadogen-stocked-db'"))
            .collect();
        assert_eq!(scripts.len(), 3, "identity, save, then the copy");
        assert!(scripts[2].contains("mariadb-dump"), "the copy ran");
        assert_eq!(
            copy_due_of(&unit_paths, "stocked", &project.id),
            copy_due::CopyDue::default(),
            "the copy landed and consumed its token"
        );
        assert!(
            !projects::has_applied_marker(&unit_paths.reference_dir, "stocked").unwrap(),
            "a pod whose Garage member is not initialized is not applied"
        );
    }

    #[sqlx::test]
    async fn the_schema_dump_is_loaded_after_the_copy_of_the_entering_gesture(pool: SqlitePool) {
        // The copy empties the member and refills it from the native side:
        // a schema loaded before it would be erased by an empty native
        // database (issue #153).
        let (_unit_dir, unit_paths) = test_unit_paths();
        let project = project_with_a_native_mariadb(&pool, "dumped", "12", 3306).await;
        dump_schema(&project);
        claim_port(&pool, &project.id, 20777).await;
        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // image exists php
            .ssh_output(ok_ssh()) // image exists mariadb
            .ssh_output(ok_ssh()) // batched deposit
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()) // restart the pod service
            .ssh_output(active()) // is-active for the identity reconciliation
            .ssh_output(ok_ssh()) // the identity SQL
            .ssh_output(volumes_created(&project.id, "dumped", &["mariadb12"])) // the volume the copy will land in is witnessed
            .ssh_output(active()) // the copy reads the member it runs in
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(0),
                stdout: "H4sIAAAAAAAAA+3BMQ==\n".into(),
                stderr: String::new(),
            }) // the member is saved
            .ssh_output(ok_ssh()) // the native data is loaded into it
            .ssh_output(active()) // the load reads the member it runs in
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(0),
                stdout: "loaded\n".into(),
                stderr: String::new(),
            }); // the schema dump goes in
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = RecordingProjectSteps::default();

        switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: Platform::MACOS_ARM64,
            },
            &project.id,
            ProjectTarget::Container(true),
            &mut steps,
        )
        .await
        .expect("the gesture succeeds");

        let calls = podman.calls();
        assert_eq!(calls.len(), 13);
        let scripts: Vec<String> = calls
            .iter()
            .filter_map(|call| member_script(call, "'fadogen-dumped-db'"))
            .collect();
        assert_eq!(scripts.len(), 4, "identity, save, copy, then the load");
        assert!(scripts[2].contains("mariadb-dump"), "the copy comes first");
        assert!(
            script_var(&scripts[3], "DUMP").is_some(),
            "the load carries the dump: {}",
            scripts[3]
        );
    }

    #[sqlx::test]
    async fn a_gesture_that_copies_nothing_still_loads_an_empty_database(pool: SqlitePool) {
        // The load does not ride on the copy: a project already in the
        // Container mode, its database wiped by hand, gets its schema back
        // from the next gesture that switches it on.
        let (_unit_dir, unit_paths) = test_unit_paths();
        let project = project_with_a_native_mariadb(&pool, "wiped", "12", 3306).await;
        dump_schema(&project);
        claim_port(&pool, &project.id, 20777).await;
        crate::domain::projects::repository::SqliteProjectRepository::new(pool.clone())
            .set_mode(&project.id, DevMode::Container)
            .await
            .unwrap();
        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // image exists php
            .ssh_output(ok_ssh()) // image exists mariadb
            .ssh_output(ok_ssh()) // batched deposit
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()) // restart the pod service
            .ssh_output(active()) // is-active for the identity reconciliation
            .ssh_output(ok_ssh()) // the identity SQL
            .ssh_output(active()) // the load reads the member it runs in
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(30),
                stdout: String::new(),
                stderr: "ERROR 1064: CREATE TABLE users".into(),
            }); // the schema dump fails
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = RecordingProjectSteps::default();

        let error = switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: Platform::MACOS_ARM64,
            },
            &project.id,
            ProjectTarget::Container(true),
            &mut steps,
        )
        .await
        .expect_err("the failed load surfaces");

        assert_eq!(podman.calls().len(), 9);
        assert!(
            matches!(&error, ServiceError::SchemaLoadFailed { name, .. } if name == "wiped"),
            "{error}"
        );
        assert!(!error.to_string().contains("CREATE TABLE"));
        // The failure does not undo the gesture: the pod is applied, and
        // the project stays in the Container mode.
        assert!(projects::has_applied_marker(&unit_paths.reference_dir, "wiped").unwrap());
        assert_eq!(
            project_mode(&pool, &project.id).await.unwrap(),
            DevMode::Container
        );
        // The page says `migrate:fresh` cannot reload this dump.
        let state = projects::recorded_pod_state(&pool, &project.id, &unit_paths.reference_dir)
            .await
            .unwrap()
            .expect("the pod was deposited");
        assert!(state.carries_schema_dump);
        // A `pg_restore` archive beside it is what Laravel would load, and
        // Fadogen does not: the page says nothing of a load it never does.
        std::fs::write(
            std::path::Path::new(&project.path).join("database/schema/mariadb-schema.dump"),
            "",
        )
        .unwrap();
        let state = projects::recorded_pod_state(&pool, &project.id, &unit_paths.reference_dir)
            .await
            .unwrap()
            .expect("the pod was deposited");
        assert!(!state.carries_schema_dump);
    }

    #[sqlx::test]
    async fn a_project_already_in_the_container_mode_never_copies_over_its_member(
        pool: SqlitePool,
    ) {
        // The data crosses at the switch, not at every gesture (ADR 0025):
        // switching a container project back on, or redepositing it, must
        // not overwrite the volume it has been writing to with whatever the
        // native instance still holds.
        let (_unit_dir, unit_paths) = test_unit_paths();
        let project = project_with_a_native_mariadb(&pool, "settled", "12", 3306).await;
        claim_port(&pool, &project.id, 20777).await;
        crate::domain::projects::repository::SqliteProjectRepository::new(pool.clone())
            .set_mode(&project.id, DevMode::Container)
            .await
            .unwrap();
        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // image exists php
            .ssh_output(ok_ssh()) // image exists mariadb
            .ssh_output(ok_ssh()) // batched deposit
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()) // restart the pod service
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(0),
                stdout: "active\n".into(),
                stderr: String::new(),
            }) // is-active for the identity reconciliation
            .ssh_output(ok_ssh()); // the identity SQL
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = RecordingProjectSteps::default();

        switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: Platform::MACOS_ARM64,
            },
            &project.id,
            ProjectTarget::Container(true),
            &mut steps,
        )
        .await
        .expect("the gesture succeeds");

        // An unscripted call would panic; the count says no copy ran.
        assert_eq!(podman.calls().len(), 7);
        let state = projects::recorded_pod_state(&pool, &project.id, &unit_paths.reference_dir)
            .await
            .unwrap()
            .expect("the pod was deposited");
        assert!(!state.carries_schema_dump, "no dump in this tree");
    }

    #[sqlx::test]
    async fn the_gesture_after_a_failed_copy_copies_again(pool: SqlitePool) {
        // The failed gesture left the project in the Container mode, so its
        // mode no longer says a copy is due: the backup it could not consume
        // does, and this is the retry ADR 0025 promises the developer.
        let (_unit_dir, unit_paths) = test_unit_paths();
        let project = project_with_a_native_mariadb(&pool, "retried", "12", 3306).await;
        claim_port(&pool, &project.id, 20777).await;
        crate::domain::projects::repository::SqliteProjectRepository::new(pool.clone())
            .set_mode(&project.id, DevMode::Container)
            .await
            .unwrap();
        // What the failed copy left behind, for this member and this way.
        std::fs::create_dir_all(&unit_paths.data_backup_dir).unwrap();
        let volume_key = projects::volume_key(&project.id).unwrap();
        std::fs::write(
            unit_paths.data_backup_dir.join(format!(
                "fadogen-retried-{volume_key}-mariadb12-data.to-container.sql.gz"
            )),
            b"gzip",
        )
        .unwrap();
        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // image exists php
            .ssh_output(ok_ssh()) // image exists mariadb
            .ssh_output(ok_ssh()) // batched deposit
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()) // restart the pod service
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(0),
                stdout: "active\n".into(),
                stderr: String::new(),
            }) // is-active for the identity reconciliation
            .ssh_output(ok_ssh()) // the identity SQL
            .ssh_output(volumes_created(&project.id, "retried", &["mariadb12"])) // the volume the copy will land in is witnessed
            .ssh_output(active()) // the copy reads the member it runs in
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(0),
                stdout: "H4sIAAAAAAAAA+3BMQ==\n".into(),
                stderr: String::new(),
            }) // the member is saved again
            .ssh_output(ok_ssh()); // the native data is loaded into it
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = RecordingProjectSteps::default();

        switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: Platform::MACOS_ARM64,
            },
            &project.id,
            ProjectTarget::Container(true),
            &mut steps,
        )
        .await
        .expect("the retry succeeds");

        assert_eq!(podman.calls().len(), 11);
        assert!(
            std::fs::read_dir(&unit_paths.data_backup_dir)
                .is_ok_and(|mut entries| entries.next().is_none()),
            "the landed copy consumed the backup"
        );
    }

    #[sqlx::test]
    async fn a_copy_that_fails_keeps_the_project_in_the_container_mode_and_surfaces(
        pool: SqlitePool,
    ) {
        // Every refusal is behind the mode write by the time a member
        // exists to copy into (review of PR #63): the failed copy reloads
        // the member from its backup and surfaces, the project stays where
        // the gesture put it, and the proxy still follows what the
        // reference copies say.
        let (_unit_dir, unit_paths) = test_unit_paths();
        let project = project_with_a_native_mariadb(&pool, "broken", "12", 3306).await;
        claim_port(&pool, &project.id, 20777).await;
        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // image exists php
            .ssh_output(ok_ssh()) // image exists mariadb
            .ssh_output(ok_ssh()) // batched deposit
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()) // restart the pod service
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(0),
                stdout: "active\n".into(),
                stderr: String::new(),
            }) // is-active for the identity reconciliation
            .ssh_output(ok_ssh()) // the identity SQL
            .ssh_output(volumes_created(&project.id, "broken", &["mariadb12"])) // the volume the copy will land in is witnessed
            .ssh_output(active()) // the copy reads the member it runs in
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(0),
                stdout: "H4sIAAAAAAAAA+3BMQ==\n".into(),
                stderr: String::new(),
            }) // the member is saved
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(21),
                stdout: String::new(),
                stderr: String::new(),
            }) // the load fails
            .ssh_output(ok_ssh()); // the member goes back to its backup
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = RecordingProjectSteps {
            podman: Some(&podman),
            ..Default::default()
        };

        let failure = switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: Platform::MACOS_ARM64,
            },
            &project.id,
            ProjectTarget::Container(true),
            &mut steps,
        )
        .await
        .expect_err("the copy's failure surfaces");
        assert!(failure.to_string().contains("copied"), "{failure}");

        assert_eq!(podman.calls().len(), 12);
        assert_eq!(
            project_mode(&pool, &project.id).await.unwrap(),
            DevMode::Container
        );
        // Save, empty, reload, THEN render: the proxy follows a gesture
        // whose copy is settled, failure included (ADR 0025).
        assert_eq!(steps.steps.last(), Some(&PStep::ApplyProxy));
        assert_eq!(steps.calls_before_the_proxy, Some(12));
    }

    /// One gesture on `project_id`, on a fixed platform: a test never
    /// inherits the platform of the host it runs on.
    async fn gesture(
        podman: &ScriptedPodman,
        pool: &SqlitePool,
        unit_paths: &UnitPaths,
        project_id: &str,
        target: ProjectTarget,
    ) -> Result<ProjectSwitch> {
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = RecordingProjectSteps::default();
        switch_project(
            &ModeHandles {
                podman,
                unit_paths,
                pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: Platform::MACOS_ARM64,
            },
            project_id,
            target,
            &mut steps,
        )
        .await
    }

    fn active() -> crate::infra::podman::CommandOutput {
        crate::infra::podman::CommandOutput {
            code: Some(0),
            stdout: "active\n".into(),
            stderr: String::new(),
        }
    }

    /// What a member's save answers: an empty gzip stream, base64-encoded.
    /// What Podman answers when asked the creation date of a project's
    /// data volumes, one per engine key, all created at the same instant.
    fn volumes_created(
        project_id: &str,
        slug: &str,
        engine_keys: &[&str],
    ) -> crate::infra::podman::CommandOutput {
        let volume_key = projects::volume_key(project_id).unwrap();
        crate::infra::podman::CommandOutput {
            code: Some(0),
            stdout: engine_keys
                .iter()
                .map(|key| {
                    format!(
                        "fadogen-{slug}-{volume_key}-{key}-data 2026-11-15 17:02:11 +0000 UTC\n"
                    )
                })
                .collect(),
            stderr: String::new(),
        }
    }

    fn saved() -> crate::infra::podman::CommandOutput {
        crate::infra::podman::CommandOutput {
            code: Some(0),
            stdout: "H4sIAAAAAAAAA+3BMQ==\n".into(),
            stderr: String::new(),
        }
    }

    /// The scripts the gesture ran in `container`, in order.
    fn scripts_run_in(podman: &ScriptedPodman, container: &str) -> Vec<String> {
        podman
            .calls()
            .iter()
            .filter_map(|call| match call {
                PodmanCall::Ssh {
                    command,
                    stdin: Some(stdin),
                } if command.get(3).is_some_and(|name| name == container) => {
                    Some(String::from_utf8(stdin.clone()).unwrap())
                }
                _ => None,
            })
            .collect()
    }

    /// An entry whose identity reconciliation fails: the mode is written,
    /// the pod deposited and started, and no backup was ever taken.
    async fn enter_and_fail_the_reconciliation(
        pool: &SqlitePool,
        unit_paths: &UnitPaths,
        project_id: &str,
    ) {
        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // image exists php
            .ssh_output(ok_ssh()) // image exists mariadb
            .ssh_output(ok_ssh()) // batched deposit
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()) // restart the pod service
            // An `activating` member is waited for since issue #203: the
            // reconciliation fails here on a state the wait does not know.
            .ssh_output(member_is("deactivating"));
        let failure = gesture(
            &podman,
            pool,
            unit_paths,
            project_id,
            ProjectTarget::Container(true),
        )
        .await
        .expect_err("the reconciliation's failure surfaces");
        assert!(failure.to_string().contains("reconciliation"), "{failure}");
        assert_eq!(
            project_mode(pool, project_id).await.unwrap(),
            DevMode::Container
        );
        assert!(
            !unit_paths.data_backup_dir.exists(),
            "the gesture failed before any backup"
        );
    }

    fn copy_due_of(unit_paths: &UnitPaths, slug: &str, project_id: &str) -> copy_due::CopyDue {
        copy_due::of_project(
            &unit_paths.reference_dir,
            slug,
            &projects::volume_key(project_id).unwrap(),
        )
        .unwrap()
    }

    #[sqlx::test]
    async fn the_gesture_after_an_entry_that_failed_before_any_backup_copies(pool: SqlitePool) {
        // The mode is written before the deposit, so an entry that fails
        // between that write and the first backup leaves a container
        // project no backup says anything about: the token written before
        // the mode is what makes the next gesture copy (issue #205).
        let (_unit_dir, unit_paths) = test_unit_paths();
        let project = project_with_a_native_mariadb(&pool, "owed", "12", 3306).await;
        claim_port(&pool, &project.id, 20777).await;
        enter_and_fail_the_reconciliation(&pool, &unit_paths, &project.id).await;
        assert!(copy_due_of(&unit_paths, "owed", &project.id).database);
        // What the project's page reads, a relaunch of the app included:
        // the token is a file, nothing in memory.
        let state = projects::recorded_pod_state(&pool, &project.id, &unit_paths.reference_dir)
            .await
            .unwrap()
            .expect("the pod was deposited");
        assert_eq!(
            state.copy_due,
            copy_due::CopyDue {
                database: true,
                cache: false
            }
        );

        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // image exists php
            .ssh_output(ok_ssh()) // image exists mariadb
            .ssh_output(ok_ssh()) // batched deposit
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()) // restart the pod service
            .ssh_output(active()) // is-active for the identity reconciliation
            .ssh_output(ok_ssh()) // the identity SQL
            .ssh_output(volumes_created(&project.id, "owed", &["mariadb12"])) // the volume the copy will land in is witnessed
            .ssh_output(active()) // the copy reads the member it runs in
            .ssh_output(saved()) // the member is saved
            .ssh_output(ok_ssh()); // the native data is loaded into it
        gesture(
            &podman,
            &pool,
            &unit_paths,
            &project.id,
            ProjectTarget::Container(true),
        )
        .await
        .expect("the second gesture succeeds");

        let scripts = scripts_run_in(&podman, "'fadogen-owed-db'");
        assert_eq!(scripts.len(), 3, "identity, save, load: {scripts:?}");
        assert!(scripts[1].contains("mariadb-dump"));
        assert!(scripts[2].contains("DROP DATABASE IF EXISTS `owed`"));
        assert_eq!(
            copy_due_of(&unit_paths, "owed", &project.id),
            copy_due::CopyDue::default(),
            "the landed copy consumed the token"
        );
    }

    #[sqlx::test]
    async fn an_entry_refused_over_a_superuser_extension_copies_once_it_is_dropped(
        pool: SqlitePool,
    ) {
        // The native database carries an extension the load could not
        // create: the copy is refused before any backup, and the token
        // stays, so the gesture that follows the extension's removal copies
        // without anything else to do (issue #309).
        let (_unit_dir, unit_paths) = test_unit_paths();
        let project = project_with_a_native_postgresql(&pool, "extended", "17", 5432).await;
        claim_port(&pool, &project.id, 20777).await;

        let refused = entry_up_to_the_restart()
            .ssh_output(active()) // is-active for the identity reconciliation
            .ssh_output(ok_ssh()) // the identity SQL
            .ssh_output(volumes_created(&project.id, "extended", &["postgresql17"])) // the volume the copy will land in is witnessed
            .ssh_output(active()) // the copy reads the member it runs in
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(0),
                stdout: "pg_stat_statements\n".into(),
                stderr: String::new(),
            }); // the probe of the source
        let failure = gesture(
            &refused,
            &pool,
            &unit_paths,
            &project.id,
            ProjectTarget::Container(true),
        )
        .await
        .expect_err("the copy is refused");
        let ServiceError::UntrustedPostgresExtensions { name, extensions } = &failure else {
            panic!("{failure}");
        };
        assert_eq!(name, "extended");
        assert_eq!(extensions, &["pg_stat_statements"]);
        let scripts = scripts_run_in(&refused, "'fadogen-extended-db'");
        assert_eq!(scripts.len(), 2, "identity, probe: {scripts:?}");
        assert!(
            !unit_paths.data_backup_dir.exists(),
            "the refusal took no backup"
        );
        assert!(copy_due_of(&unit_paths, "extended", &project.id).database);

        let dropped = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // image exists php
            .ssh_output(ok_ssh()) // image exists postgres
            .ssh_output(ok_ssh()) // batched deposit
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()) // start the pod service
            .ssh_output(volumes_created(&project.id, "extended", &["postgresql17"])) // the witnessed volumes are the same
            .ssh_output(volumes_created(&project.id, "extended", &["postgresql17"])) // the volume the copy will land in is witnessed
            .ssh_output(active()) // the copy reads the member it runs in
            .ssh_output(ok_ssh()) // the probe finds nothing left
            .ssh_output(saved()) // the member is saved
            .ssh_output(ok_ssh()); // the native data is loaded into it
        gesture(
            &dropped,
            &pool,
            &unit_paths,
            &project.id,
            ProjectTarget::Container(true),
        )
        .await
        .expect("the gesture after the removal copies");
        let scripts = scripts_run_in(&dropped, "'fadogen-extended-db'");
        assert_eq!(scripts.len(), 3, "probe, save, load: {scripts:?}");
        assert!(scripts[1].contains("pg_dump"));
        assert_eq!(
            copy_due_of(&unit_paths, "extended", &project.id),
            copy_due::CopyDue::default(),
            "the landed copy consumed the token"
        );
    }

    #[sqlx::test]
    async fn a_project_switched_off_keeps_what_it_is_owed_until_it_is_switched_on(
        pool: SqlitePool,
    ) {
        // A stopped pod has no member to copy into: the gesture that
        // switches it off runs no copy, and the token outlives it.
        let (_unit_dir, unit_paths) = test_unit_paths();
        let project = project_with_a_native_mariadb(&pool, "paused", "12", 3306).await;
        claim_port(&pool, &project.id, 20777).await;
        enter_and_fail_the_reconciliation(&pool, &unit_paths, &project.id).await;

        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // batched deposit without [Install]
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()) // stop the pod service
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(3),
                stdout: "inactive\n".into(),
                stderr: String::new(),
            }); // is-active for the identity reconciliation
        gesture(
            &podman,
            &pool,
            &unit_paths,
            &project.id,
            ProjectTarget::Container(false),
        )
        .await
        .expect("the project is switched off");

        assert!(scripts_run_in(&podman, "'fadogen-paused-db'").is_empty());
        assert!(copy_due_of(&unit_paths, "paused", &project.id).database);
    }

    /// What `is-active` answers for a member in `state`.
    fn member_is(state: &str) -> crate::infra::podman::CommandOutput {
        crate::infra::podman::CommandOutput {
            code: Some(3),
            stdout: format!("{state}\n"),
            stderr: String::new(),
        }
    }

    /// The start of an entry with a MariaDB member, up to the restart of
    /// the pod service: what follows is the member's own activity.
    fn entry_up_to_the_restart() -> ScriptedPodman {
        ScriptedPodman::new()
            .ssh_output(ok_ssh()) // image exists php
            .ssh_output(ok_ssh()) // image exists mariadb
            .ssh_output(ok_ssh()) // batched deposit
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()) // restart the pod service
    }

    #[sqlx::test]
    async fn a_copy_owed_to_a_database_member_waits_for_it_when_the_receipt_is_current(
        pool: SqlitePool,
    ) {
        // The receipt of the first gesture is current, so the second one
        // skips the reconciliation and nobody has read the member when its
        // copy starts: the copy is what waits for it (issue #204).
        let (_unit_dir, unit_paths) = test_unit_paths();
        let project = project_with_a_native_mariadb(&pool, "replayed", "12", 3306).await;
        claim_port(&pool, &project.id, 20777).await;

        let first = entry_up_to_the_restart()
            .ssh_output(active()) // is-active for the identity reconciliation
            .ssh_output(ok_ssh()) // the identity SQL
            .ssh_output(volumes_created(&project.id, "replayed", &["mariadb12"])) // the volume the copy will land in is witnessed
            .ssh_output(active()) // the copy reads the member it runs in
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(1),
                stdout: String::new(),
                stderr: String::new(),
            }); // the member cannot be saved
        gesture(
            &first,
            &pool,
            &unit_paths,
            &project.id,
            ProjectTarget::Container(true),
        )
        .await
        .expect_err("the copy's failure surfaces");
        assert!(copy_due_of(&unit_paths, "replayed", &project.id).database);

        let second = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // image exists php
            .ssh_output(ok_ssh()) // image exists mariadb
            .ssh_output(ok_ssh()) // batched deposit
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()) // start the pod service
            .ssh_output(volumes_created(&project.id, "replayed", &["mariadb12"])) // the witnessed volumes are the same
            .ssh_output(volumes_created(&project.id, "replayed", &["mariadb12"])) // the volume the copy will land in is witnessed
            .ssh_output(member_is("activating"))
            .ssh_output(active()) // the member settled
            .ssh_output(saved()) // the member is saved
            .ssh_output(ok_ssh()); // the native data is loaded into it
        gesture(
            &second,
            &pool,
            &unit_paths,
            &project.id,
            ProjectTarget::Container(true),
        )
        .await
        .expect("the copy waits, then passes");

        let scripts = scripts_run_in(&second, "'fadogen-replayed-db'");
        assert_eq!(scripts.len(), 2, "save, load, no identity SQL: {scripts:?}");
        assert_eq!(
            copy_due_of(&unit_paths, "replayed", &project.id),
            copy_due::CopyDue::default()
        );
    }

    #[sqlx::test]
    async fn the_launch_replays_the_copy_a_running_pod_is_still_owed(pool: SqlitePool) {
        // Issue #363: a VM killed under the copy left its token standing,
        // and the Machine brought the pod back with an empty member. The
        // launch that finds it running copies before calling it settled,
        // instead of serving the empty member until the next gesture.
        let (_unit_dir, unit_paths) = test_unit_paths();
        let project = project_with_a_native_mariadb(&pool, "relaunched", "12", 3306).await;
        claim_port(&pool, &project.id, 20777).await;
        let failed = entry_up_to_the_restart()
            .ssh_output(active()) // is-active for the identity reconciliation
            .ssh_output(ok_ssh()) // the identity SQL
            .ssh_output(volumes_created(&project.id, "relaunched", &["mariadb12"])) // the volume the copy will land in is witnessed
            .ssh_output(active()) // the copy reads the member it runs in
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(1),
                stdout: String::new(),
                stderr: String::new(),
            }); // the member cannot be saved
        gesture(
            &failed,
            &pool,
            &unit_paths,
            &project.id,
            ProjectTarget::Container(true),
        )
        .await
        .expect_err("the copy's failure surfaces");
        assert!(copy_due_of(&unit_paths, "relaunched", &project.id).database);

        let pod = projects::resolve_project_pods(
            &pool,
            &unit_paths.reference_dir,
            &unit_paths.php_settings_root,
        )
        .await
        .unwrap()
        .pods
        .remove(0);
        let launch = ScriptedPodman::new()
            .ssh_output(active()) // the pod's service runs
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(0),
                stdout: "active\nactive\nactive\n".into(),
                stderr: String::new(),
            }) // its members and the network run
            .ssh_output(ok_ssh()) // the database accepts connections
            .ssh_output(volumes_created(&project.id, "relaunched", &["mariadb12"])) // the witnessed volume is the same
            .ssh_output(volumes_created(&project.id, "relaunched", &["mariadb12"])) // the volume the copy will land in is witnessed
            .ssh_output(active()) // the copy reads the member it runs in
            .ssh_output(saved()) // the member is saved
            .ssh_output(ok_ssh()); // the native data is loaded into it
        let (emitter, events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let served = super::super::serving::settle_at_launch(
            &ModeHandles {
                podman: &launch,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: Platform::MACOS_ARM64,
            },
            &pod,
        )
        .await
        .expect("the launch copies what the member is owed");
        assert!(served, "the pod was found serving");

        let scripts = scripts_run_in(&launch, "'fadogen-relaunched-db'");
        assert_eq!(scripts.len(), 3, "readiness, save, load: {scripts:?}");
        assert_eq!(
            copy_due_of(&unit_paths, "relaunched", &project.id),
            copy_due::CopyDue::default()
        );
        assert!(
            events
                .lock()
                .unwrap()
                .iter()
                .any(|event| event == crate::shared::constants::events::MODE_DATA_COPY_COMPLETE),
            "{events:?}"
        );
    }

    #[sqlx::test]
    async fn the_launch_loads_a_schema_dump_still_owed_with_no_copy_due(pool: SqlitePool) {
        // A load that failed after its copy consumed the token is retried
        // by the next launch: the load keeps a database with a table, so
        // it runs at every pass rather than behind a copy.
        let (_unit_dir, unit_paths) = test_unit_paths();
        let project = project_with_a_native_mariadb(&pool, "owed", "12", 3306).await;
        dump_schema(&project);
        claim_port(&pool, &project.id, 20777).await;
        let pod = projects::resolve_project_pod(
            &pool,
            &unit_paths.php_settings_root,
            &unit_paths.reference_dir,
            &project.id,
            true,
            None,
            NativeBuilds::all_served(),
        )
        .await
        .unwrap();
        let launch = ScriptedPodman::new()
            .ssh_output(active()) // the pod's service runs
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(0),
                stdout: "active\nactive\nactive\n".into(),
                stderr: String::new(),
            }) // its members and the network run
            .ssh_output(ok_ssh()) // the database accepts connections
            .ssh_output(active()) // the load reads the member it runs in
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(0),
                stdout: "loaded\n".into(),
                stderr: String::new(),
            }); // the schema dump goes in
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());

        let served = super::super::serving::settle_at_launch(
            &ModeHandles {
                podman: &launch,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: Platform::MACOS_ARM64,
            },
            &pod,
        )
        .await
        .expect("the launch loads the owed schema");

        assert!(served, "the pod was found serving");
        let scripts = scripts_run_in(&launch, "'fadogen-owed-db'");
        assert_eq!(scripts.len(), 2, "readiness, then the load: {scripts:?}");
        assert!(script_var(&scripts[1], "DUMP").is_some(), "{}", scripts[1]);
    }

    #[sqlx::test]
    async fn the_launch_leaves_a_pod_stopped_by_hand_alone(pool: SqlitePool) {
        // Its stop is kept (ADR 0017): nothing is read past its service,
        // and nothing is owed to it until it runs again.
        let (_unit_dir, unit_paths) = test_unit_paths();
        let project = project_with_a_native_mariadb(&pool, "stopped", "12", 3306).await;
        claim_port(&pool, &project.id, 20777).await;
        let pod = projects::resolve_project_pod(
            &pool,
            &unit_paths.php_settings_root,
            &unit_paths.reference_dir,
            &project.id,
            true,
            None,
            NativeBuilds::all_served(),
        )
        .await
        .unwrap();
        let launch = ScriptedPodman::new().ssh_output(member_is("inactive"));
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());

        let served = super::super::serving::settle_at_launch(
            &ModeHandles {
                podman: &launch,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: Platform::MACOS_ARM64,
            },
            &pod,
        )
        .await
        .unwrap();
        assert!(!served, "a stopped pod is not found serving");

        assert_eq!(
            launch.calls(),
            vec![PodmanCall::ssh(&[
                "systemctl",
                "--user",
                "is-active",
                "fadogen-stopped-pod.service",
            ])]
        );
    }

    /// Gives the project at `path` a Redis cache of its own keys, with the
    /// native instance of the same major its copy crosses from.
    async fn give_a_native_redis(pool: &SqlitePool, path: &str, app_name: &str) {
        let env = std::path::Path::new(path).join(".env");
        let mut content = std::fs::read_to_string(&env).unwrap();
        content.push_str(&format!(
            "APP_NAME={app_name}\nCACHE_STORE=redis\nREDIS_PORT=6379\n"
        ));
        std::fs::write(&env, content).unwrap();
        crate::domain::services::datastore::repository::register_service(
            pool,
            &crate::domain::services::datastore::model::ServiceVersion::new(
                crate::domain::services::datastore::model::ServiceType::Redis,
                "8",
                "0.0.0",
                "sha",
                6379,
            ),
        )
        .await
        .unwrap();
    }

    #[sqlx::test]
    async fn a_copy_owed_to_a_cache_member_waits_for_it_when_the_receipt_is_current(
        pool: SqlitePool,
    ) {
        // The cache member has a service of its own that no reconciliation
        // reads, whatever the receipt says: its copy waits for it too
        // (issue #204).
        let (_unit_dir, unit_paths) = test_unit_paths();
        let project = project_with_a_native_mariadb(&pool, "cached", "12", 3306).await;
        claim_port(&pool, &project.id, 20777).await;
        give_a_native_redis(&pool, &project.path, "cached").await;

        let first = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // image exists php
            .ssh_output(ok_ssh()) // image exists mariadb
            .ssh_output(ok_ssh()) // image exists redis
            .ssh_output(ok_ssh()) // batched deposit
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()) // restart the pod service
            .ssh_output(active()) // is-active for the identity reconciliation
            .ssh_output(ok_ssh()) // the identity SQL
            .ssh_output(volumes_created(
                &project.id,
                "cached",
                &["mariadb12", "redis8"],
            )) // the volume the copy will land in is witnessed
            .ssh_output(active()) // the copy reads the database member
            .ssh_output(saved()) // the database member is saved
            .ssh_output(ok_ssh()) // the native database is loaded into it
            .ssh_output(member_is("failed")); // the cache member did not start
        let failure = gesture(
            &first,
            &pool,
            &unit_paths,
            &project.id,
            ProjectTarget::Container(true),
        )
        .await
        .expect_err("the cache's failure surfaces");
        assert!(
            failure.to_string().contains("the member failed to start"),
            "{failure}"
        );
        assert!(
            scripts_run_in(&first, "'fadogen-cached-cache'").is_empty(),
            "no phase runs in a member that did not start"
        );
        assert!(copy_due_of(&unit_paths, "cached", &project.id).cache);

        let second = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // image exists php
            .ssh_output(ok_ssh()) // image exists mariadb
            .ssh_output(ok_ssh()) // image exists redis
            .ssh_output(ok_ssh()) // batched deposit
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()) // start the pod service
            .ssh_output(volumes_created(
                &project.id,
                "cached",
                &["mariadb12", "redis8"],
            )) // the witnessed volumes are the same
            .ssh_output(volumes_created(&project.id, "cached", &["redis8"])) // the volume the copy will land in is witnessed
            .ssh_output(member_is("activating"))
            .ssh_output(active()) // the cache member settled
            .ssh_output(saved()) // the cache member is saved
            .ssh_output(ok_ssh()); // the native keys are loaded into it
        gesture(
            &second,
            &pool,
            &unit_paths,
            &project.id,
            ProjectTarget::Container(true),
        )
        .await
        .expect("the copy waits, then passes");

        assert_eq!(scripts_run_in(&second, "'fadogen-cached-cache'").len(), 2);
        assert_eq!(
            copy_due_of(&unit_paths, "cached", &project.id),
            copy_due::CopyDue::default()
        );
    }

    #[sqlx::test]
    async fn the_copies_of_a_windows_host_reach_the_native_side_on_the_gateway_address(
        pool: SqlitePool,
    ) {
        // In the Windows Machine `host.containers.internal` leads nowhere:
        // the database and the cache members read their native instances on
        // the address that reaches the host loopback (ADR 0025).
        let (_unit_dir, unit_paths) = test_unit_paths();
        let project = project_with_a_native_mariadb(&pool, "ported", "12", 3306).await;
        claim_port(&pool, &project.id, 20777).await;
        give_a_native_redis(&pool, &project.path, "ported").await;
        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // image exists php
            .ssh_output(ok_ssh()) // image exists mariadb
            .ssh_output(ok_ssh()) // image exists redis
            .ssh_output(ok_ssh()) // batched deposit
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()) // restart the pod service
            .ssh_output(active()) // is-active for the identity reconciliation
            .ssh_output(ok_ssh()) // the identity SQL
            .ssh_output(volumes_created(
                &project.id,
                "ported",
                &["mariadb12", "redis8"],
            )) // the volume the copy will land in is witnessed
            .ssh_output(active()) // the copy reads the database member
            .ssh_output(saved()) // the database member is saved
            .ssh_output(ok_ssh()) // the native database is loaded into it
            .ssh_output(active()) // the copy reads the cache member
            .ssh_output(saved()) // the cache member is saved
            .ssh_output(ok_ssh()); // the native keys are loaded into it
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = RecordingProjectSteps::default();

        switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: WINDOWS_X64,
            },
            &project.id,
            ProjectTarget::Container(true),
            &mut steps,
        )
        .await
        .expect("the gesture succeeds");

        let database = scripts_run_in(&podman, "'fadogen-ported-db'");
        let load = database.last().expect("the database is loaded");
        assert_eq!(
            script_var(load, "GATEWAY").as_deref(),
            Some("192.168.127.254"),
            "{load}"
        );
        let cache = scripts_run_in(&podman, "'fadogen-ported-cache'");
        let load = cache.last().expect("the cache is loaded");
        assert_eq!(
            script_var(load, "GATEWAY").as_deref(),
            Some("192.168.127.254"),
            "{load}"
        );
        for script in database.iter().chain(&cache) {
            assert!(!script.contains("host.containers.internal"), "{script}");
        }
    }

    #[sqlx::test]
    async fn a_member_whose_copy_landed_is_never_copied_over_by_the_retry_of_the_other(
        pool: SqlitePool,
    ) {
        // One token per member: the database landed and the pod has been
        // writing to it since, so the retry the cache is owed must not
        // carry the native database over it again.
        let (_unit_dir, unit_paths) = test_unit_paths();
        let project = project_with_a_native_mariadb(&pool, "halfway", "12", 3306).await;
        claim_port(&pool, &project.id, 20777).await;
        give_a_native_redis(&pool, &project.path, "halfway").await;

        let first = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // image exists php
            .ssh_output(ok_ssh()) // image exists mariadb
            .ssh_output(ok_ssh()) // image exists redis
            .ssh_output(ok_ssh()) // batched deposit
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()) // restart the pod service
            .ssh_output(active()) // is-active for the identity reconciliation
            .ssh_output(ok_ssh()) // the identity SQL
            .ssh_output(volumes_created(
                &project.id,
                "halfway",
                &["mariadb12", "redis8"],
            )) // the volume the copy will land in is witnessed
            .ssh_output(active()) // the copy reads the member it runs in
            .ssh_output(saved()) // the database member is saved
            .ssh_output(ok_ssh()) // the native database is loaded into it
            .ssh_output(active()) // the copy reads the member it runs in
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(1),
                stdout: String::new(),
                stderr: String::new(),
            }); // the cache member cannot be saved
        gesture(
            &first,
            &pool,
            &unit_paths,
            &project.id,
            ProjectTarget::Container(true),
        )
        .await
        .expect_err("the cache's failure surfaces");
        assert_eq!(
            copy_due_of(&unit_paths, "halfway", &project.id),
            copy_due::CopyDue {
                database: false,
                cache: true
            }
        );
        assert!(
            std::fs::read_dir(&unit_paths.data_backup_dir)
                .is_ok_and(|mut entries| entries.next().is_none()),
            "no backup stands: the token alone remembers the cache"
        );

        let second = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // image exists php
            .ssh_output(ok_ssh()) // image exists mariadb
            .ssh_output(ok_ssh()) // image exists redis
            .ssh_output(ok_ssh()) // batched deposit
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()) // start the pod service
            .ssh_output(volumes_created(
                &project.id,
                "halfway",
                &["mariadb12", "redis8"],
            )) // the witnessed volumes are the same
            .ssh_output(volumes_created(&project.id, "halfway", &["redis8"])) // the volume the copy will land in is witnessed
            .ssh_output(active()) // the copy reads the member it runs in
            .ssh_output(saved()) // the cache member is saved
            .ssh_output(ok_ssh()); // the native keys are loaded into it
        gesture(
            &second,
            &pool,
            &unit_paths,
            &project.id,
            ProjectTarget::Container(true),
        )
        .await
        .expect("the second gesture succeeds");

        assert!(
            scripts_run_in(&second, "'fadogen-halfway-db'").is_empty(),
            "the database member is left to what the pod wrote"
        );
        assert_eq!(scripts_run_in(&second, "'fadogen-halfway-cache'").len(), 2);
        assert_eq!(
            copy_due_of(&unit_paths, "halfway", &project.id),
            copy_due::CopyDue::default()
        );
    }

    #[sqlx::test]
    async fn a_copy_whose_volume_cannot_be_witnessed_is_refused_and_stays_owed(pool: SqlitePool) {
        // Witnessed after the copy, a witness that could not be written
        // would leave a landed copy with its token consumed and nothing that
        // ever retries it. Witnessed before, it refuses the copy: the token
        // stands, and the next gesture tries both again.
        let (_unit_dir, unit_paths) = test_unit_paths();
        let project = project_with_a_native_mariadb(&pool, "unwitnessed", "12", 3306).await;
        claim_port(&pool, &project.id, 20777).await;
        let entry = entry_up_to_the_restart()
            .ssh_output(active()) // is-active for the identity reconciliation
            .ssh_output(ok_ssh()) // the identity SQL
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(125),
                stdout: String::new(),
                stderr: "Error: database is locked".into(),
            }); // the volume cannot be inspected
        gesture(
            &entry,
            &pool,
            &unit_paths,
            &project.id,
            ProjectTarget::Container(true),
        )
        .await
        .expect_err("the missing witness surfaces");

        assert_eq!(
            scripts_run_in(&entry, "'fadogen-unwitnessed-db'").len(),
            1,
            "the identity SQL alone, no copy phase"
        );
        assert!(copy_due_of(&unit_paths, "unwitnessed", &project.id).database);
    }

    #[sqlx::test]
    async fn a_volume_recreated_since_its_copy_never_comes_back_over_the_native_data(
        pool: SqlitePool,
    ) {
        // The Machine was removed and created again: the pod runs on fresh
        // empty volumes. The return reads the witness of the copy, finds
        // another volume, and leaves the native instance alone, the only
        // truth left of the project's data (issue #360).
        let (_unit_dir, unit_paths) = test_unit_paths();
        let project = project_with_a_native_mariadb(&pool, "recreated", "12", 3306).await;
        claim_port(&pool, &project.id, 20777).await;
        let entry = entry_up_to_the_restart()
            .ssh_output(active()) // is-active for the identity reconciliation
            .ssh_output(ok_ssh()) // the identity SQL
            .ssh_output(volumes_created(&project.id, "recreated", &["mariadb12"])) // the volume the copy will land in is witnessed
            .ssh_output(active()) // the copy reads the member it runs in
            .ssh_output(saved()) // the member is saved
            .ssh_output(ok_ssh()); // the native data is loaded into it
        gesture(
            &entry,
            &pool,
            &unit_paths,
            &project.id,
            ProjectTarget::Container(true),
        )
        .await
        .expect("the entry copies");
        assert_eq!(
            copy_due_of(&unit_paths, "recreated", &project.id),
            copy_due::CopyDue::default()
        );

        // Only the read of the volume is scripted: a copy phase would panic
        // on its first call.
        let volume_key = projects::volume_key(&project.id).unwrap();
        let recreated = ScriptedPodman::new().ssh_output(crate::infra::podman::CommandOutput {
            code: Some(0),
            stdout: format!(
                "fadogen-recreated-{volume_key}-mariadb12-data 2026-11-15 18:40:52 +0000 UTC\n"
            ),
            stderr: String::new(),
        });
        let (emitter, _events) = recording_emitter();
        data_copy::copy_back_to_native(
            &recreated,
            &pool,
            &unit_paths,
            &project.id,
            &emitter,
            Platform::MACOS_ARM64,
        )
        .await
        .expect("the return goes through without a copy");

        assert_eq!(recreated.calls().len(), 1);
        assert!(copy_due_of(&unit_paths, "recreated", &project.id).database);
    }

    #[sqlx::test]
    async fn a_member_never_filled_comes_back_to_native_without_a_copy(pool: SqlitePool) {
        // The native instance is still the only truth of a member whose
        // token stands: copying that empty member back would destroy it.
        // No copy phase runs for it, and the return consumes the token.
        let (_unit_dir, unit_paths) = test_unit_paths();
        let project = project_with_a_native_mariadb(&pool, "hollow", "12", 3306).await;
        claim_port(&pool, &project.id, 20777).await;
        enter_and_fail_the_reconciliation(&pool, &unit_paths, &project.id).await;

        let inputs = projects::native_plan_inputs(&pool, &unit_paths.reference_dir, &project.id)
            .await
            .unwrap();
        assert!(inputs.copy_due.database, "the plan is told the copy is due");

        // Nothing scripted: a copy phase would panic on its first call.
        let untouched = ScriptedPodman::new();
        let (emitter, _events) = recording_emitter();
        data_copy::copy_back_to_native(
            &untouched,
            &pool,
            &unit_paths,
            &project.id,
            &emitter,
            Platform::MACOS_ARM64,
        )
        .await
        .expect("the return goes through without a copy");
        assert!(untouched.calls().is_empty());

        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // batched deposit without [Install]
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()) // stop the pod service
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(3),
                stdout: "inactive\n".into(),
                stderr: String::new(),
            }); // is-active for the identity reconciliation
        gesture(
            &podman,
            &pool,
            &unit_paths,
            &project.id,
            ProjectTarget::Native,
        )
        .await
        .expect("the return succeeds");

        assert_eq!(
            project_mode(&pool, &project.id).await.unwrap(),
            DevMode::Native
        );
        assert_eq!(
            copy_due_of(&unit_paths, "hollow", &project.id),
            copy_due::CopyDue::default(),
            "the return consumed the token"
        );
    }

    #[sqlx::test]
    async fn an_entry_whose_token_cannot_be_written_is_refused_and_mutates_nothing(
        pool: SqlitePool,
    ) {
        // The last refusal before the mode write: a mode written with no
        // token is the very defect of issue #205.
        let (_unit_dir, unit_paths) = test_unit_paths();
        let project = project_with_a_native_mariadb(&pool, "refused", "12", 3306).await;
        claim_port(&pool, &project.id, 20777).await;
        // A file where the tokens' directory goes: nothing can be written
        // under it.
        std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
        std::fs::write(unit_paths.reference_dir.join(".copy-due"), "#").unwrap();
        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // image exists php
            .ssh_output(ok_ssh()); // image exists mariadb

        let failure = gesture(
            &podman,
            &pool,
            &unit_paths,
            &project.id,
            ProjectTarget::Container(true),
        )
        .await
        .expect_err("the gesture is refused");

        assert!(failure.to_string().contains("copy-due token"), "{failure}");
        assert_eq!(
            project_mode(&pool, &project.id).await.unwrap(),
            DevMode::Native
        );
        assert_eq!(podman.calls().len(), 2, "nothing was deposited");
        assert!(
            !unit_paths
                .reference_dir
                .join("fadogen-refused.pod")
                .exists()
        );
    }

    #[sqlx::test]
    async fn a_purge_that_fails_leaves_no_copy_due_token_behind(pool: SqlitePool) {
        // The purge refuses before the tokens: a token left by a refused
        // entry is harmless, but the order says nothing moved at all.
        let (_unit_dir, unit_paths) = test_unit_paths();
        let project = project_with_a_native_mariadb(&pool, "unpurged", "12", 3306).await;
        claim_port(&pool, &project.id, 20777).await;
        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // image exists php
            .ssh_output(ok_ssh()); // image exists mariadb
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = RecordingProjectSteps {
            purge_failure: Some(purge_refused()),
            ..RecordingProjectSteps::default()
        };

        let failure = switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: WINDOWS_X64,
            },
            &project.id,
            ProjectTarget::Container(true),
            &mut steps,
        )
        .await
        .expect_err("the gesture is refused");

        assert!(
            matches!(failure, ServiceError::PathCachesNotPurged { .. }),
            "{failure:?}"
        );
        assert_eq!(
            copy_due_of(&unit_paths, "unpurged", &project.id),
            copy_due::CopyDue::default()
        );
    }

    #[sqlx::test]
    async fn the_orphan_sweep_removes_the_tokens_of_a_deleted_project(pool: SqlitePool) {
        let (_unit_dir, unit_paths) = test_unit_paths();
        let living = project_with_a_native_mariadb(&pool, "living", "12", 3306).await;
        let living_key = projects::volume_key(&living.id).unwrap();
        for volume in [
            format!("fadogen-living-{living_key}-mariadb12-data"),
            "fadogen-deleted-e5f6a7b8-mariadb12-data".to_string(),
        ] {
            copy_due::mark(
                &unit_paths.reference_dir,
                &volume,
                copy_due::CopyMember::Database,
            )
            .unwrap();
        }

        // Nothing scripted: no Unit is removed, the tokens alone go.
        let removed = projects::remove_orphan_project_units(
            &ScriptedPodman::new(),
            &pool,
            &unit_paths.reference_dir,
        )
        .await
        .unwrap();

        assert!(removed);
        assert!(copy_due_of(&unit_paths, "living", &living.id).database);
        assert_eq!(
            copy_due::of_project(&unit_paths.reference_dir, "deleted", "e5f6a7b8").unwrap(),
            copy_due::CopyDue::default()
        );
    }

    #[sqlx::test]
    async fn an_internal_reconciliation_of_a_native_project_touches_nothing(pool: SqlitePool) {
        // The internal redeposit follows the project's mode (ADR 0025): a
        // project that went Native has no pod to reconcile, the Machine is
        // never touched, and no port is allocated behind the user's back.
        // The refusal is data, not an error, read under the lock, so the
        // caller stays atomic across a concurrent gesture and decides what
        // the refusal means (review of PR #63).
        let (_unit_dir, unit_paths) = test_unit_paths();
        let alpha = create_project(&pool, "alpha", "8.4").await;
        crate::domain::projects::repository::SqliteProjectRepository::new(pool.clone())
            .set_mode(&alpha.id, DevMode::Native)
            .await
            .expect("the project went native");
        let podman = ScriptedPodman::new();
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = RecordingProjectSteps::default();

        let outcome = switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: Platform::MACOS_ARM64,
            },
            &alpha.id,
            ProjectTarget::ContainerRecorded,
            &mut steps,
        )
        .await
        .expect("the refusal is data, not an error");

        assert_eq!(outcome, ProjectSwitch::NotInContainerMode);
        assert!(podman.calls().is_empty());
        assert!(steps.steps.is_empty());
        let row = crate::domain::projects::repository::SqliteProjectRepository::new(pool.clone())
            .get_by_id(&alpha.id)
            .await
            .unwrap();
        assert_eq!(row.container_port, None);
    }

    #[sqlx::test]
    async fn switch_project_on_refuses_when_the_pull_fails_and_mutates_nothing(pool: SqlitePool) {
        // The pre-pull runs before any mutation (ADR 0015): a registry
        // unreachable refuses the gesture, nothing is deposited and the
        // desired state stays what it was.
        let (_unit_dir, unit_paths) = test_unit_paths();
        let alpha = create_project(&pool, "alpha", "8.4").await;
        claim_port(&pool, &alpha.id, 20777).await;
        let podman = ScriptedPodman::new()
            .ssh_output(absent_ssh()) // image exists php: missing
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(125),
                stderr: "pinging container registry: connection refused".into(),
                ..Default::default()
            }); // pull fails
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = RecordingProjectSteps::default();

        let err = switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: Platform::MACOS_ARM64,
            },
            &alpha.id,
            ProjectTarget::Container(true),
            &mut steps,
        )
        .await
        .expect_err("a failed pull refuses the gesture");

        assert!(matches!(err, ServiceError::ImagePullFailed { .. }));
        assert_eq!(steps.steps, vec![PStep::EnsureRuntime]);
        assert_eq!(podman.calls().len(), 2);
        assert!(!unit_paths.reference_dir.join("fadogen-alpha.pod").exists());
    }

    #[sqlx::test]
    async fn switch_project_on_refuses_when_the_write_probe_fails(pool: SqlitePool) {
        let (_unit_dir, unit_paths) = test_unit_paths();
        let alpha = create_project(&pool, "alpha", "8.4").await;
        claim_port(&pool, &alpha.id, 20777).await;
        let podman = ScriptedPodman::new().ssh_output(ok_ssh()); // image exists php
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = RecordingProjectSteps {
            probe_failure: Some(ServiceError::WriteProbeFailed {
                path: "/Users/dev/projects/alpha".into(),
                detail: "permission denied".into(),
            }),
            ..Default::default()
        };

        let err = switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: Platform::MACOS_ARM64,
            },
            &alpha.id,
            ProjectTarget::Container(true),
            &mut steps,
        )
        .await
        .expect_err("a failed probe refuses the gesture");

        assert!(matches!(err, ServiceError::WriteProbeFailed { .. }));
        // The probe ran, then nothing mutated: no deposit, no proxy.
        assert_eq!(
            steps.steps,
            vec![PStep::EnsureRuntime, PStep::Probe("alpha".into())]
        );
        assert_eq!(podman.calls().len(), 1);
        assert!(!unit_paths.reference_dir.join("fadogen-alpha.pod").exists());
    }

    /// Project switch steps that mutate the project mid-probe, standing in
    /// for a user gesture landing while the unlocked pull runs.
    struct MutatingProjectSteps {
        pool: SqlitePool,
        project_id: String,
        /// PHP version applied to the row on the first probe.
        new_php: Option<&'static str>,
        /// Whether the first probe deletes the row entirely.
        delete: bool,
    }

    impl ProjectSwitchSteps for MutatingProjectSteps {
        async fn verify_serving(
            &mut self,
            _podman: &impl PodmanPort,
            _pod: &crate::domain::services::mode::projects::ProjectPod,
        ) -> Result<()> {
            Ok(())
        }

        async fn ensure_container_runtime(&mut self) -> Result<()> {
            Ok(())
        }

        async fn stop_project_tunnel(&mut self) {}

        async fn ensure_project_fpm(&mut self, _php_version: &str) -> Result<()> {
            Ok(())
        }

        async fn probe_project_write(
            &mut self,
            _pod: &crate::domain::services::mode::projects::ProjectPod,
        ) -> Result<()> {
            let repo = crate::domain::projects::repository::SqliteProjectRepository::new(
                self.pool.clone(),
            );
            if let Some(version) = self.new_php.take() {
                repo.update_php_version(&self.project_id, version)
                    .await
                    .expect("update php version");
            }
            if self.delete {
                self.delete = false;
                repo.delete(&self.project_id).await.expect("delete project");
            }
            Ok(())
        }

        async fn apply_project_proxy(&mut self) -> Result<()> {
            Ok(())
        }
    }

    #[sqlx::test]
    async fn switch_project_redeposits_the_fresh_spec_resolved_under_the_lock(pool: SqlitePool) {
        // The unlocked pull can take minutes: a PHP version or .env change
        // landing meanwhile must not be overwritten by the stale spec
        // resolved before the pull. The resolution is redone under the
        // lock, and when it needs other images the gesture releases the
        // lock and pulls again (review of PR #63).
        let (_unit_dir, unit_paths) = test_unit_paths();
        let alpha = create_project(&pool, "alpha", "8.4").await;
        claim_port(&pool, &alpha.id, 20777).await;
        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // image exists php 8.4: present
            .ssh_output(ok_ssh()) // image exists php 8.3: present (fresh spec)
            .ssh_output(ok_ssh()) // batched deposit of the pod and its member
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()); // restart fadogen-alpha-pod.service
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = MutatingProjectSteps {
            pool: pool.clone(),
            project_id: alpha.id.clone(),
            new_php: Some("8.3"),
            delete: false,
        };

        switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: Platform::MACOS_ARM64,
            },
            &alpha.id,
            ProjectTarget::Container(true),
            &mut steps,
        )
        .await
        .expect("the gesture succeeds on the fresh spec");

        let calls = podman.calls();
        assert_eq!(calls.len(), 5);
        assert_eq!(
            calls[0],
            PodmanCall::ssh(&[
                "podman",
                "image",
                "exists",
                "docker.io/serversideup/php:8.4.28-frankenphp-v5.2.4",
            ])
        );
        // The fresh spec needs another image: pulled (checked) before any
        // mutation, never left to the implicit `Pull=missing`.
        assert_eq!(
            calls[1],
            PodmanCall::ssh(&[
                "podman",
                "image",
                "exists",
                "docker.io/serversideup/php:8.3.37-frankenphp-v5.2.4",
            ])
        );
        // What landed is the fresh spec, not the stale one.
        let member =
            std::fs::read_to_string(unit_paths.reference_dir.join("fadogen-alpha-php.container"))
                .unwrap();
        assert!(member.contains("php:8.3.37-frankenphp-v5.2.4"));
    }

    #[sqlx::test]
    async fn switch_project_refuses_when_the_project_vanished_during_the_pull(pool: SqlitePool) {
        // The project can be deleted while the unlocked pull runs: the
        // re-resolution under the lock surfaces it, and nothing is
        // deposited, the deletion cleanup must not be undone by a stale
        // spec (review of PR #63).
        let (_unit_dir, unit_paths) = test_unit_paths();
        let alpha = create_project(&pool, "alpha", "8.4").await;
        claim_port(&pool, &alpha.id, 20777).await;
        let podman = ScriptedPodman::new().ssh_output(ok_ssh()); // image exists php
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = MutatingProjectSteps {
            pool: pool.clone(),
            project_id: alpha.id.clone(),
            new_php: None,
            delete: true,
        };

        let err = switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: Platform::MACOS_ARM64,
            },
            &alpha.id,
            ProjectTarget::Container(true),
            &mut steps,
        )
        .await
        .expect_err("the vanished project refuses the gesture");

        assert!(matches!(err, ServiceError::InvalidInput(_)));
        assert_eq!(podman.calls().len(), 1);
        assert!(!unit_paths.reference_dir.join("fadogen-alpha.pod").exists());
    }

    #[sqlx::test]
    async fn switch_project_on_never_starts_a_pod_whose_copy_write_failed(pool: SqlitePool) {
        // Enabling a deposited switched-off pod: the remote write succeeds
        // but the atomic host-copy write fails, so the surviving copy still
        // says OFF while the remote Quadlet says ON. Starting it would make
        // the UI and the Caddy proxy disagree with the running pod, and
        // systemd would bring it back at the next Machine boot against the
        // recorded desired state (review of PR #63). The gesture must not
        // start the pod, and re-pins the remote file to the surviving
        // copy, so the state stays OFF everywhere.
        let (_unit_dir, unit_paths) = test_unit_paths();
        let alpha = create_project(&pool, "copyfail", "8.4").await;
        claim_port(&pool, &alpha.id, 20777).await;
        std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
        let off_copy = format!(
            "# FadogenProject={}\n[Pod]\nPodName=fadogen-copyfail\nPublishPort=127.0.0.1:20777:8080\n",
            projects::volume_key(&alpha.id).unwrap()
        );
        std::fs::write(
            unit_paths.reference_dir.join("fadogen-copyfail.pod"),
            &off_copy,
        )
        .unwrap();
        // A directory squatting the atomic write's temporary name: the
        // remote deposit succeeds, the host copy write of the .pod fails.
        std::fs::create_dir(unit_paths.reference_dir.join("fadogen-copyfail.pod.tmp")).unwrap();
        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // image exists php: present
            .ssh_output(ok_ssh()) // batched deposit (remote OK, host copy fails)
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()) // re-pin: redeposit the surviving OFF copy
            .ssh_output(ok_ssh()); // re-pin: daemon-reload
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = RecordingProjectSteps::default();

        let err = switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: Platform::MACOS_ARM64,
            },
            &alpha.id,
            ProjectTarget::Container(true),
            &mut steps,
        )
        .await
        .expect_err("the failed copy write surfaces");

        assert!(matches!(
            err,
            ServiceError::UnitFailed { detail, .. } if detail.contains("reference copy")
        ));
        let calls = podman.calls();
        assert_eq!(calls.len(), 5);
        // No start or restart was ever issued: the re-pin deposit carries
        // the surviving OFF rendering back to the Machine.
        assert!(calls.iter().all(|call| {
            !matches!(call, PodmanCall::Ssh { command, .. }
                if command.contains(&"start".to_string()) || command.contains(&"restart".to_string()))
        }));
        assert_eq!(
            calls[3],
            raw_deposit_call("fadogen-copyfail.pod", &off_copy)
        );
        // The copy still records OFF and no marker advanced.
        let reference =
            std::fs::read_to_string(unit_paths.reference_dir.join("fadogen-copyfail.pod")).unwrap();
        assert_eq!(reference, off_copy);
        assert!(
            !unit_paths
                .reference_dir
                .join("fadogen-copyfail.applied")
                .exists()
        );
    }

    #[sqlx::test]
    async fn compiled_laravel_rebuilds_on_request_without_php_or_a_native_copy(pool: SqlitePool) {
        let (dir, unit_paths) = test_unit_paths();
        let tree = dir.path().join("checkout");
        std::fs::create_dir(&tree).unwrap();
        std::fs::write(
            tree.join("go.mod"),
            "module app\nrequire go.laravel.com v0.4.0",
        )
        .unwrap();
        std::fs::write(tree.join(".env.example"), "APP_KEY=\n").unwrap();
        let project =
            crate::domain::projects::repository::SqliteProjectRepository::new(pool.clone())
                .create(
                    crate::domain::projects::model::CreateProjectRequest {
                        name: "shop".to_string(),
                        path: tree.to_string_lossy().into_owned(),
                        watched_directory_id: None,
                        mode: DevMode::Native,
                        container_born_on: false,
                        octane: false,
                    },
                    "https://shop.dev.localhost",
                    "default",
                )
                .await
                .unwrap();
        claim_port(&pool, &project.id, 20777).await;
        let podman = (0..12).fold(ScriptedPodman::new(), |p, _| p.ssh_output(ok_ssh()));
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = RecordingProjectSteps::default();
        for target in [
            ProjectTarget::Container(true),
            ProjectTarget::ContainerRecorded,
            ProjectTarget::Container(true),
        ] {
            switch_project(
                &ModeHandles {
                    podman: &podman,
                    unit_paths: &unit_paths,
                    pool: &pool,
                    emitter: &emitter,
                    mode_switch_lock: &lock,
                    platform: Platform::MACOS_ARM64,
                },
                &project.id,
                target,
                &mut steps,
            )
            .await
            .unwrap();
        }
        let calls = podman.calls();
        let restart =
            PodmanCall::ssh(&["systemctl", "--user", "restart", "fadogen-shop-pod.service"]);
        assert_eq!(calls.iter().filter(|call| **call == restart).count(), 2);
        assert!(calls.contains(&PodmanCall::ssh(&[
            "systemctl",
            "--user",
            "start",
            "fadogen-shop-pod.service"
        ])));
        assert!(tree.join(".env").is_file());
        assert_eq!(
            project_mode(&pool, &project.id).await.unwrap(),
            DevMode::Container
        );
    }

    #[sqlx::test]
    async fn switch_project_on_starts_instead_of_restarting_when_already_applied(pool: SqlitePool) {
        // The applied marker records the exact configuration the pod last
        // ran (or was stopped) with: when it is current, a restart would
        // needlessly recycle a healthy pod, `start`, a no-op on an active
        // service, is the right gesture (same rule as the mode switch).
        let (_unit_dir, unit_paths) = test_unit_paths();
        let alpha = create_project(&pool, "alpha", "8.4").await;
        claim_port(&pool, &alpha.id, 20777).await;
        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // image exists php
            .ssh_output(ok_ssh()) // batched deposit
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()) // restart (first gesture, no marker)
            .ssh_output(ok_ssh()) // image exists php (second gesture)
            .ssh_output(ok_ssh()) // batched deposit
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()); // start (marker current)
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = RecordingProjectSteps::default();

        switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: Platform::MACOS_ARM64,
            },
            &alpha.id,
            ProjectTarget::Container(true),
            &mut steps,
        )
        .await
        .expect("first gesture succeeds");
        switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: Platform::MACOS_ARM64,
            },
            &alpha.id,
            ProjectTarget::Container(true),
            &mut steps,
        )
        .await
        .expect("second gesture succeeds");

        let calls = podman.calls();
        assert_eq!(calls.len(), 8);
        assert_eq!(
            calls[3],
            PodmanCall::ssh(&[
                "systemctl",
                "--user",
                "restart",
                "fadogen-alpha-pod.service"
            ])
        );
        assert_eq!(
            calls[7],
            PodmanCall::ssh(&["systemctl", "--user", "start", "fadogen-alpha-pod.service"])
        );
    }

    #[sqlx::test]
    async fn a_switch_on_recycles_once_a_running_pod_whose_member_went_down(pool: SqlitePool) {
        // Issue #362: a member stopped behind the app while its pod ran.
        // `start` is a no-op on the running pod, so the developer's gesture
        // restarts it once, and succeeds when the pod then serves.
        let (_unit_dir, unit_paths) = test_unit_paths();
        let alpha = create_project(&pool, "alpha", "8.4").await;
        claim_port(&pool, &alpha.id, 20777).await;
        let down = crate::infra::podman::CommandOutput {
            code: Some(3),
            stdout: "inactive\nactive\n".into(),
            stderr: String::new(),
        };
        let up = crate::infra::podman::CommandOutput {
            code: Some(0),
            stdout: "active\nactive\n".into(),
            stderr: String::new(),
        };
        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // image exists php
            .ssh_output(ok_ssh()) // batched deposit
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()) // restart (first gesture, no marker)
            .ssh_output(up.clone()) // the pod serves
            .ssh_output(ok_ssh()) // image exists php (second gesture)
            .ssh_output(ok_ssh()) // batched deposit
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()) // start (marker current)
            .ssh_output(down) // the PHP member went down
            .ssh_output(ok_ssh()) // restart
            .ssh_output(up); // the pod serves
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = RecordingProjectSteps {
            verify_serving_for_real: true,
            ..RecordingProjectSteps::default()
        };
        let handles = ModeHandles {
            podman: &podman,
            unit_paths: &unit_paths,
            pool: &pool,
            emitter: &emitter,
            mode_switch_lock: &lock,
            platform: Platform::MACOS_ARM64,
        };

        for _ in 0..2 {
            switch_project(
                &handles,
                &alpha.id,
                ProjectTarget::Container(true),
                &mut steps,
            )
            .await
            .expect("the gesture succeeds");
        }

        let calls = podman.calls();
        assert_eq!(calls.len(), 12);
        assert_eq!(
            calls[8],
            PodmanCall::ssh(&["systemctl", "--user", "start", "fadogen-alpha-pod.service"])
        );
        assert_eq!(
            calls[10],
            PodmanCall::ssh(&[
                "systemctl",
                "--user",
                "restart",
                "fadogen-alpha-pod.service"
            ])
        );
        assert!(projects::has_applied_marker(&unit_paths.reference_dir, "alpha").unwrap());
    }

    #[sqlx::test]
    async fn switch_project_off_repins_the_surviving_copy_and_never_stops_on_a_failed_deposit(
        pool: SqlitePool,
    ) {
        // The pod file's OFF rendering did not verifiably land: the
        // surviving copy still says ON. Stopping anyway would leave the
        // proxy routing to a stopped pod while the recorded state, read by
        // the UI and by the next switch, says ON (review of PR #63): the
        // gesture stops nothing, re-pins the remote file to the surviving
        // ON copy so every side stays consistent, and the failure surfaces
        // for the user to retry.
        let (_unit_dir, unit_paths) = test_unit_paths();
        let alpha = create_project(&pool, "alpha", "8.4").await;
        claim_port(&pool, &alpha.id, 20777).await;
        std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
        let deposited = format!(
            "# FadogenProject={}\n[Pod]\nPodName=fadogen-alpha\n\n[Install]\nWantedBy=default.target\n",
            projects::volume_key(&alpha.id).unwrap()
        );
        std::fs::write(
            unit_paths.reference_dir.join("fadogen-alpha.pod"),
            &deposited,
        )
        .unwrap();
        // The member's copy survives from the same earlier deposit: the
        // repair re-pins it alongside the pod instead of removing it.
        let member_copy = "[Container]\nImage=docker.io/serversideup/php:8.4.20-frankenphp\n";
        std::fs::write(
            unit_paths.reference_dir.join("fadogen-alpha-php.container"),
            member_copy,
        )
        .unwrap();
        let podman = ScriptedPodman::new()
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(1),
                stderr: "disk full".into(),
                ..Default::default()
            }) // the batched deposit fails: nothing of the batch landed
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()) // re-pin: redeposit the surviving ON pod copy
            .ssh_output(ok_ssh()) // re-pin: daemon-reload
            .ssh_output(ok_ssh()) // re-pin: redeposit the surviving member copy
            .ssh_output(ok_ssh()); // re-pin: daemon-reload
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = RecordingProjectSteps::default();

        let err = switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: Platform::MACOS_ARM64,
            },
            &alpha.id,
            ProjectTarget::Container(false),
            &mut steps,
        )
        .await
        .expect_err("the failed deposit surfaces");

        assert!(matches!(
            err,
            ServiceError::UnitFailed { name, .. } if name.contains("fadogen-alpha.pod")
        ));
        let calls = podman.calls();
        assert_eq!(calls.len(), 6);
        // No stop was ever issued, and the re-pin carried the surviving ON
        // rendering back to the Machine.
        assert!(calls.iter().all(|call| {
            !matches!(call, PodmanCall::Ssh { command, .. }
                if command.contains(&"stop".to_string()))
        }));
        assert_eq!(calls[2], raw_deposit_call("fadogen-alpha.pod", &deposited));
        // The partial deposit still mutated the Machine: the startup
        // snapshot is superseded all the same.
        assert_eq!(
            steps.steps,
            vec![PStep::EnsureRuntime, PStep::StopTunnel, PStep::ApplyProxy]
        );
        // The copy did not advance: the desired state is still on, and the
        // marker stays pending for the next gesture to retry.
        let reference =
            std::fs::read_to_string(unit_paths.reference_dir.join("fadogen-alpha.pod")).unwrap();
        assert_eq!(reference, deposited);
        assert!(
            !unit_paths
                .reference_dir
                .join("fadogen-alpha.applied")
                .exists()
        );
    }

    #[sqlx::test]
    async fn switch_project_off_still_stops_when_only_a_member_copy_fails(pool: SqlitePool) {
        // The `.pod` OFF rendering IS recorded, only a member's host copy
        // failed. Suppressing the stop would leave the pod running with OFF
        // recorded, and the next startup's try-restart would keep it alive
        // and mark it applied: the failed member is repaired first, then
        // the stop still runs (review of PR #63).
        let (_unit_dir, unit_paths) = test_unit_paths();
        let alpha = create_project(&pool, "offmember", "8.4").await;
        claim_port(&pool, &alpha.id, 20777).await;
        std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
        std::fs::write(
            unit_paths.reference_dir.join("fadogen-offmember.pod"),
            format!(
                "# FadogenProject={}\n[Pod]\nPodName=fadogen-offmember\n\n[Install]\nWantedBy=default.target\n",
                projects::volume_key(&alpha.id).unwrap()
            ),
        )
        .unwrap();
        // The member's copy write fails; no earlier copy exists.
        std::fs::create_dir(
            unit_paths
                .reference_dir
                .join("fadogen-offmember-php.container.tmp"),
        )
        .unwrap();
        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // deposit fadogen-offmember.pod (OFF, recorded)
            .ssh_output(ok_ssh()) // deposit fadogen-offmember-php.container (copy fails)
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()) // repair: stop the unrecorded member
            .ssh_output(ok_ssh()) // repair: rm its remote file
            .ssh_output(ok_ssh()) // repair: daemon-reload
            .ssh_output(ok_ssh()); // stop fadogen-offmember-pod.service, still runs
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = RecordingProjectSteps::default();

        let err = switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: Platform::MACOS_ARM64,
            },
            &alpha.id,
            ProjectTarget::Container(false),
            &mut steps,
        )
        .await
        .expect_err("the failed member copy surfaces");

        assert!(matches!(err, ServiceError::UnitFailed { .. }));
        assert_eq!(
            podman.calls().last(),
            Some(&PodmanCall::ssh(&[
                "systemctl",
                "--user",
                "stop",
                "fadogen-offmember-pod.service",
            ]))
        );
        // The recorded state is OFF, as deposited.
        assert!(
            !projects::project_is_switched_on(
                &unit_paths.reference_dir,
                "offmember",
                &projects::volume_key(&alpha.id).unwrap(),
            )
            .unwrap()
        );
    }

    #[sqlx::test]
    async fn switch_project_on_skips_the_start_when_stale_removal_fails(pool: SqlitePool) {
        // The .env moved its database to another engine and removing the
        // stale member failed: starting the pod would bring the old member
        // back up alongside the new one on the same port (review of
        // PR #63). The deposit still lands, no service gesture runs, the
        // stale marker is cleared so the next launch retries, and the
        // failure surfaces.
        let (_unit_dir, unit_paths) = test_unit_paths();
        let alpha = create_project(&pool, "stalefail", "8.4").await;
        claim_port(&pool, &alpha.id, 20777).await;
        std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
        // A stale member deposited by a past .env, its identity-bearing
        // pod copy landed with it, or the family would read as an
        // identity-less residue and be swept instead (review of PR #63).
        std::fs::write(
            unit_paths.reference_dir.join("fadogen-stalefail.pod"),
            format!(
                "# FadogenProject={}\n[Pod]\nPodName=fadogen-stalefail\n",
                projects::volume_key(&alpha.id).unwrap()
            ),
        )
        .unwrap();
        std::fs::write(
            unit_paths
                .reference_dir
                .join("fadogen-stalefail-db.container"),
            "[Container]\n",
        )
        .unwrap();
        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // image exists php: present
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(1),
                stderr: "job canceled".into(),
                ..Default::default()
            }); // stop of the stale member fails: removal aborts, NO deposit, NO start
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = RecordingProjectSteps::default();

        let err = switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: Platform::MACOS_ARM64,
            },
            &alpha.id,
            ProjectTarget::Container(true),
            &mut steps,
        )
        .await
        .expect_err("the failed stale removal surfaces");

        assert!(matches!(err, ServiceError::UnitFailed { .. }));
        // The ON deposit never runs while the stale member survives: an
        // enabled pod definition beside it would be started by a Machine
        // reboot, replacement and survivor on the same port (review of
        // PR #63). The prior recorded rendering stays untouched.
        let calls = podman.calls();
        assert_eq!(calls.len(), 2);
        assert!(calls.iter().all(|call| {
            !matches!(call, PodmanCall::Ssh { command, .. }
                if command.contains(&"start".to_string()) || command.contains(&"restart".to_string()))
        }));
        let copy = std::fs::read_to_string(unit_paths.reference_dir.join("fadogen-stalefail.pod"))
            .unwrap();
        assert!(copy.contains("PodName=fadogen-stalefail"));
        assert!(!copy.contains("[Install]"));
        assert!(
            !unit_paths
                .reference_dir
                .join("fadogen-stalefail.applied")
                .exists()
        );
    }

    #[sqlx::test]
    async fn a_failed_stop_reverts_the_desired_state_to_on(pool: SqlitePool) {
        // The OFF rendering landed but the running pod refused to stop:
        // leaving OFF recorded, a relaunch would read the still-active pod
        // as a manually started stale disabled one, recycle it onto the OFF
        // rendering and mark it applied, running forever against the
        // recorded state (review of PR #63). The desired state is reverted
        // to ON instead: the running pod, the copy and the UI agree again,
        // and the surfaced failure invites a retry.
        let (_unit_dir, unit_paths) = test_unit_paths();
        let alpha = create_project(&pool, "stopfail", "8.4").await;
        claim_port(&pool, &alpha.id, 20777).await;
        std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
        std::fs::write(
            unit_paths.reference_dir.join("fadogen-stopfail.pod"),
            format!(
                "# FadogenProject={}\n[Pod]\nPodName=fadogen-stopfail\n\n[Install]\nWantedBy=default.target\n",
                projects::volume_key(&alpha.id).unwrap()
            ),
        )
        .unwrap();
        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // batched deposit of the OFF rendering
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(1),
                stderr: "job canceled".into(),
                ..Default::default()
            }) // stop fadogen-stopfail-pod.service fails
            .ssh_output(ok_ssh()) // revert: redeposit the ON rendering
            .ssh_output(ok_ssh()); // revert: daemon-reload
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = RecordingProjectSteps::default();

        let err = switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: Platform::MACOS_ARM64,
            },
            &alpha.id,
            ProjectTarget::Container(false),
            &mut steps,
        )
        .await
        .expect_err("the failed stop surfaces");

        assert!(matches!(
            err,
            ServiceError::UnitFailed { .. } | ServiceError::MachineUnavailable(_)
        ));
        assert_eq!(podman.calls().len(), 5);
        // The desired state reads ON again: the running pod and the record
        // agree, and a relaunch will not convert the failed stop into a
        // recycled OFF pod.
        assert!(
            projects::project_is_switched_on(
                &unit_paths.reference_dir,
                "stopfail",
                &projects::volume_key(&alpha.id).unwrap(),
            )
            .unwrap()
        );
    }

    #[sqlx::test]
    async fn switch_project_on_removes_a_member_whose_first_copy_never_landed(pool: SqlitePool) {
        // The member's remote file landed while its very first host copy
        // write failed: an untracked runnable `.container` that
        // stale-member removal and the orphan sweep, both host-copy driven
        //, could never see again (review of PR #63). The gesture starts
        // nothing and removes the unrecorded member from the Machine; the
        // next gesture redeposits it whole.
        let (_unit_dir, unit_paths) = test_unit_paths();
        let alpha = create_project(&pool, "memberfail", "8.4").await;
        claim_port(&pool, &alpha.id, 20777).await;
        std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
        // A directory squatting the member copy's temporary name: the
        // remote deposit succeeds, the host copy write fails, and no
        // earlier copy of the member exists.
        std::fs::create_dir(
            unit_paths
                .reference_dir
                .join("fadogen-memberfail-php.container.tmp"),
        )
        .unwrap();
        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // image exists php: present
            .ssh_output(ok_ssh()) // batched deposit (remote OK, member copy fails)
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()) // repair: stop the unrecorded member
            .ssh_output(ok_ssh()) // repair: rm its remote file
            .ssh_output(ok_ssh()); // repair: daemon-reload
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = RecordingProjectSteps::default();

        let err = switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: Platform::MACOS_ARM64,
            },
            &alpha.id,
            ProjectTarget::Container(true),
            &mut steps,
        )
        .await
        .expect_err("the failed member copy surfaces");

        assert!(matches!(
            err,
            ServiceError::UnitFailed { detail, .. } if detail.contains("reference copy")
        ));
        let calls = podman.calls();
        assert_eq!(calls.len(), 6);
        assert!(calls.iter().all(|call| {
            !matches!(call, PodmanCall::Ssh { command, .. }
                if command.contains(&"start".to_string()) || command.contains(&"restart".to_string()))
        }));
        assert_eq!(
            calls[3],
            PodmanCall::ssh(&[
                "systemctl",
                "--user",
                "stop",
                "fadogen-memberfail-php.service",
            ])
        );
        assert_eq!(
            calls[4],
            PodmanCall::ssh(&[
                "rm",
                "-f",
                &format!("{}/'fadogen-memberfail-php.container'", units::QUADLET_DIR),
            ])
        );
        assert!(
            !unit_paths
                .reference_dir
                .join("fadogen-memberfail.applied")
                .exists()
        );
    }

    #[sqlx::test]
    async fn a_failed_enable_gesture_invalidates_the_stale_marker(pool: SqlitePool) {
        // The pod was OFF with a current marker; enabling it makes that
        // marker stale, and a start that fails would leave it behind, the
        // next launch would then see an enabled inactive pod WITH a marker,
        // skip the retry reserved for marker-less pods, and re-mark it
        // applied while it stays down for good (review of PR #63). A failed
        // enable clears the marker so the launch retry can tell this from a
        // pod stopped by hand.
        let (_unit_dir, unit_paths) = test_unit_paths();
        let alpha = create_project(&pool, "markstale", "8.4").await;
        claim_port(&pool, &alpha.id, 20777).await;
        std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
        std::fs::write(
            unit_paths.reference_dir.join("fadogen-markstale.pod"),
            format!(
                "# FadogenProject={}\n[Pod]\nPodName=fadogen-markstale\n",
                projects::volume_key(&alpha.id).unwrap()
            ),
        )
        .unwrap();
        std::fs::write(
            unit_paths.reference_dir.join("fadogen-markstale.applied"),
            "# the OFF configuration, current until this gesture",
        )
        .unwrap();
        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // image exists php: present
            .ssh_output(ok_ssh()) // batched deposit of the pod and its member
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(1),
                stderr: "start request repeated too quickly".into(),
                ..Default::default()
            }); // restart fadogen-markstale-pod.service fails
        let (emitter, _events) = recording_emitter();
        let lock = tokio::sync::Mutex::new(());
        let mut steps = RecordingProjectSteps::default();

        let err = switch_project(
            &ModeHandles {
                podman: &podman,
                unit_paths: &unit_paths,
                pool: &pool,
                emitter: &emitter,
                mode_switch_lock: &lock,
                platform: Platform::MACOS_ARM64,
            },
            &alpha.id,
            ProjectTarget::Container(true),
            &mut steps,
        )
        .await
        .expect_err("the failed start surfaces");

        assert!(matches!(err, ServiceError::UnitFailed { .. }));
        // The stale marker is gone: the next launch retries the start
        // instead of re-marking the pod applied while it stays down.
        assert!(
            !unit_paths
                .reference_dir
                .join("fadogen-markstale.applied")
                .exists()
        );
        // The desired state DID advance: the copy records ON.
        assert!(
            projects::project_is_switched_on(
                &unit_paths.reference_dir,
                "markstale",
                &projects::volume_key(&alpha.id).unwrap(),
            )
            .unwrap()
        );
    }

    #[sqlx::test]
    async fn mode_status_reports_the_machine_state_when_the_engine_is_available(pool: SqlitePool) {
        let (_unit_dir, unit_paths) = test_unit_paths();
        let caddy_running = RwLock::new(None);
        let podman = ScriptedPodman::new()
            .version(Some("6.0.2"))
            .machines(vec![Machine {
                name: crate::infra::podman::DEFAULT_MACHINE_NAME.into(),
                running: false,
                starting: false,
            }]);

        let status = get_mode_status(
            &podman,
            Platform::MACOS_ARM64,
            Some(&unit_paths),
            &caddy_running,
            &pool,
        )
        .await
        .unwrap();

        assert!(status.has_machine);
        assert_eq!(status.machine, Some(MachineState::Stopped));
        // Native mode, Machine not running: the Units are not probed at all.
        assert_eq!(status.units, None);
        assert_eq!(
            podman.calls(),
            vec![PodmanCall::ClientVersion, PodmanCall::ListMachines]
        );
    }

    #[sqlx::test]
    async fn mode_status_offers_the_container_mode_on_windows_with_its_machine(pool: SqlitePool) {
        // Windows runs the Container mode in the WSL Machine of Podman
        // (issue #234): an Engine above the floor and a WSL that can run
        // the Machine leave nothing blocking it, and the dashboard reads a
        // Machine as on macOS.
        let (_unit_dir, unit_paths) = test_unit_paths();
        let caddy_running = RwLock::new(None);
        let podman = ScriptedPodman::new()
            .version(Some("6.1.2"))
            .wsl_status(Ok(Some(crate::infra::podman::WslStatus::Ready)))
            .machines(vec![Machine {
                name: crate::infra::podman::DEFAULT_MACHINE_NAME.into(),
                running: false,
                starting: false,
            }]);

        let status = get_mode_status(
            &podman,
            Platform {
                os: "windows",
                arch: "x86_64",
            },
            Some(&unit_paths),
            &caddy_running,
            &pool,
        )
        .await
        .unwrap();

        assert!(status.podman.platform_supported);
        assert_eq!(status.podman.unavailable_reason, None);
        assert!(status.has_machine);
        assert_eq!(status.machine, Some(MachineState::Stopped));
    }

    #[sqlx::test]
    async fn mode_status_on_a_local_host_says_no_machine_and_observes_the_units(pool: SqlitePool) {
        // A local host has no Machine to list and is always ready: the
        // Units are observed straight away. No machine list is scripted, so
        // a `podman machine list` would panic.
        // The pods of a local host carry their own network, so the static
        // catalog is empty there and only the deposited pod is asked about.
        let (_unit_dir, unit_paths) = test_unit_paths();
        create_project(&pool, "alpha", "8.4").await;
        std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
        projects::write_pod_copy(&unit_paths.reference_dir, "alpha", "a1b2c3d4", true);
        let caddy_running = RwLock::new(None);
        let podman = ScriptedPodman::on(Channel::Local)
            .version(Some("6.0.2"))
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(0),
                stdout: "active\n".into(),
                ..Default::default()
            });

        let status = get_mode_status(
            &podman,
            Platform::MACOS_ARM64,
            Some(&unit_paths),
            &caddy_running,
            &pool,
        )
        .await
        .unwrap();

        assert!(!status.has_machine);
        assert_eq!(status.machine, None);
        let names: Vec<String> = status
            .units
            .expect("the Units are observed")
            .into_iter()
            .map(|unit| unit.name)
            .collect();
        assert_eq!(names, ["fadogen-alpha-pod.service"]);
        assert!(!podman.calls().contains(&PodmanCall::ListMachines));
    }

    #[sqlx::test]
    async fn mode_status_on_a_local_host_says_no_machine_even_without_an_engine(pool: SqlitePool) {
        let caddy_running = RwLock::new(None);
        let podman = ScriptedPodman::on(Channel::Local).version(None);

        let status = get_mode_status(&podman, Platform::MACOS_ARM64, None, &caddy_running, &pool)
            .await
            .unwrap();

        assert!(!status.has_machine);
        assert_eq!(status.machine, None);
        assert_eq!(podman.calls(), vec![PodmanCall::ClientVersion]);
    }

    #[sqlx::test]
    async fn mode_status_reports_the_units_with_a_container_project_on_a_running_machine(
        pool: SqlitePool,
    ) {
        let (_unit_dir, unit_paths) = test_unit_paths();
        // One container project is what makes the Machine worth observing
        // (ADR 0025).
        create_project(&pool, "alpha", "8.4").await;
        let caddy_running = RwLock::new(None);
        let podman = ScriptedPodman::new()
            .version(Some("6.0.2"))
            .machines(running_default_machine())
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(0),
                stdout: "active\n".into(),
                ..Default::default()
            });

        let status = get_mode_status(
            &podman,
            Platform::MACOS_ARM64,
            Some(&unit_paths),
            &caddy_running,
            &pool,
        )
        .await
        .unwrap();

        assert_eq!(status.machine, Some(MachineState::Running));
        assert_eq!(
            status.units,
            Some(vec![units::UnitStatus {
                name: "fadogen-network.service".into(),
                active: true,
                desired_active: true,
                project: None,
            }])
        );
    }

    #[sqlx::test]
    async fn mode_status_observes_the_deposited_project_units_too(pool: SqlitePool) {
        // A failed project pod, or a failed member of a healthy pod, must
        // be visible: the observation covers the static catalog AND every
        // deposited project Unit, derived from the host reference copies
        // with no database resolution, so a deleted project's still
        // deposited pod shows too. Each answer carries its owning project,
        // which is what sends it to that project's page instead of the
        // dashboard's catalog section.
        let (_unit_dir, unit_paths) = test_unit_paths();
        create_project(&pool, "alpha", "8.4").await;
        std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
        projects::write_pod_copy(&unit_paths.reference_dir, "alpha", "a1b2c3d4", false);
        std::fs::write(
            unit_paths.reference_dir.join("fadogen-alpha-php.container"),
            "[Container]\n",
        )
        .unwrap();
        let caddy_running = RwLock::new(None);
        let podman = ScriptedPodman::new()
            .version(Some("6.0.2"))
            .machines(running_default_machine())
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(3),
                stdout: "active\nfailed\nfailed\n".into(),
                ..Default::default()
            });

        let status = get_mode_status(
            &podman,
            Platform::MACOS_ARM64,
            Some(&unit_paths),
            &caddy_running,
            &pool,
        )
        .await
        .unwrap();

        assert_eq!(
            podman.calls()[2],
            PodmanCall::ssh(&[
                "systemctl",
                "--user",
                "is-active",
                "fadogen-network.service",
                "fadogen-alpha-pod.service",
                "fadogen-alpha-php.service",
            ])
        );
        assert_eq!(
            status.units,
            Some(vec![
                units::UnitStatus {
                    name: "fadogen-network.service".into(),
                    active: true,
                    desired_active: true,
                    project: None,
                },
                // The deposited pod carries no [Install]: expected off, so
                // neither it nor the member its service drives may be
                // painted as failed.
                units::UnitStatus {
                    name: "fadogen-alpha-pod.service".into(),
                    active: false,
                    desired_active: false,
                    project: Some(units::ProjectUnit {
                        identity: "a1b2c3d4".into(),
                        role: units::UnitRole::Pod,
                    }),
                },
                units::UnitStatus {
                    name: "fadogen-alpha-php.service".into(),
                    active: false,
                    desired_active: false,
                    project: Some(units::ProjectUnit {
                        identity: "a1b2c3d4".into(),
                        role: units::UnitRole::Php,
                    }),
                },
            ])
        );
    }

    #[test]
    fn observable_units_attribute_every_deposited_unit_to_its_project() {
        // The same list feeds the dashboard observation and the log
        // allowlist: the catalog belongs to no project, and is all the
        // dashboard section keeps, while a pod AND its members carry the
        // identity the deposited `.pod` records, which is how a project's
        // own page picks its Units out of one global observation
        // (ADR 0017). Pod first, then the members in catalog order.
        let (_unit_dir, unit_paths) = test_unit_paths();
        std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
        projects::write_pod_copy(&unit_paths.reference_dir, "alpha", "a1b2c3d4", true);
        for role in ["db", "php", "cache"] {
            std::fs::write(
                unit_paths
                    .reference_dir
                    .join(format!("fadogen-alpha-{role}.container")),
                "[Container]\n",
            )
            .unwrap();
        }

        let units = observable_units(&unit_paths, Channel::Machine).unwrap();

        assert_eq!(
            units::observed(&units),
            [
                ("fadogen-network.service", None, true),
                ("fadogen-alpha-pod.service", Some("a1b2c3d4"), true),
                ("fadogen-alpha-php.service", Some("a1b2c3d4"), true),
                ("fadogen-alpha-db.service", Some("a1b2c3d4"), true),
                ("fadogen-alpha-cache.service", Some("a1b2c3d4"), true),
            ]
        );
    }

    #[test]
    fn a_local_host_observes_no_shared_network_beside_its_project_units() {
        // Over a local channel the pods join no network Unit (ADR 0025):
        // the observation, and the log allowlist it feeds, hold the
        // project Units alone.
        let (_unit_dir, unit_paths) = test_unit_paths();
        std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
        projects::write_pod_copy(&unit_paths.reference_dir, "alpha", "a1b2c3d4", true);
        std::fs::write(
            unit_paths.reference_dir.join("fadogen-alpha-php.container"),
            "[Container]\n",
        )
        .unwrap();

        let units = observable_units(&unit_paths, Channel::Local).unwrap();

        assert_eq!(
            units::observed(&units),
            [
                ("fadogen-alpha-pod.service", Some("a1b2c3d4"), true),
                ("fadogen-alpha-php.service", Some("a1b2c3d4"), true),
            ]
        );
    }

    #[test]
    fn the_members_of_a_switched_off_pod_are_expected_inactive_too() {
        // A pod deposited without its [Install] is off on purpose, and its
        // members are driven by its service alone: painting them as failed
        // would turn a deliberate switch-off into three red dots (review
        // of PR #63).
        let (_unit_dir, unit_paths) = test_unit_paths();
        std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
        projects::write_pod_copy(&unit_paths.reference_dir, "alpha", "a1b2c3d4", false);
        std::fs::write(
            unit_paths.reference_dir.join("fadogen-alpha-php.container"),
            "[Container]\n",
        )
        .unwrap();

        let units = observable_units(&unit_paths, Channel::Machine).unwrap();

        assert_eq!(
            units::observed(&units),
            [
                ("fadogen-network.service", None, true),
                ("fadogen-alpha-pod.service", Some("a1b2c3d4"), false),
                ("fadogen-alpha-php.service", Some("a1b2c3d4"), false),
            ]
        );
    }

    #[test]
    fn a_deposited_unit_no_pod_copy_can_attribute_is_not_observed() {
        // Only the `.pod` copy names the owning project: a member left
        // behind by a partial deposit, and a pod whose copy carries no
        // identity line, belong to nobody. Attributing them to the catalog
        // would show a project's container in the dashboard section the
        // catalog owns. Each is ISOLATED, like an unreadable copy: the
        // healthy projects stay observed (review of PR #63).
        let (_unit_dir, unit_paths) = test_unit_paths();
        std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
        std::fs::write(
            unit_paths
                .reference_dir
                .join("fadogen-orphan-php.container"),
            "[Container]\n",
        )
        .unwrap();
        std::fs::write(
            unit_paths.reference_dir.join("fadogen-nameless.pod"),
            "[Pod]\n",
        )
        .unwrap();
        projects::write_pod_copy(&unit_paths.reference_dir, "alpha", "a1b2c3d4", true);

        let units = observable_units(&unit_paths, Channel::Machine).unwrap();

        assert_eq!(
            units::observed(&units),
            [
                ("fadogen-network.service", None, true),
                ("fadogen-alpha-pod.service", Some("a1b2c3d4"), true),
            ]
        );
    }

    #[sqlx::test]
    async fn mode_status_skips_the_machine_when_the_engine_is_unavailable(pool: SqlitePool) {
        let (_unit_dir, unit_paths) = test_unit_paths();
        let caddy_running = RwLock::new(None);
        let podman = ScriptedPodman::new().version(None);

        let status = get_mode_status(
            &podman,
            Platform::MACOS_ARM64,
            Some(&unit_paths),
            &caddy_running,
            &pool,
        )
        .await
        .unwrap();

        assert_eq!(status.machine, None);
        assert_eq!(podman.calls(), vec![PodmanCall::ClientVersion]);
    }

    #[sqlx::test]
    async fn mode_status_degrades_a_failed_machine_observation_to_unknown(pool: SqlitePool) {
        let (_unit_dir, unit_paths) = test_unit_paths();
        let caddy_running = RwLock::new(None);
        let podman = ScriptedPodman::new()
            .version(Some("6.0.2"))
            .machines_result(Err(command_failed("machine list", "cannot connect")));

        let status = get_mode_status(
            &podman,
            Platform::MACOS_ARM64,
            Some(&unit_paths),
            &caddy_running,
            &pool,
        )
        .await
        .unwrap();

        assert_eq!(status.machine, None);
        assert!(status.podman.unavailable_reason.is_none());
    }
}
