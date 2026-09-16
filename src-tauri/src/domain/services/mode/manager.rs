//! Mode switching logic.

use log::info;
use sqlx::SqlitePool;
use tokio::sync::RwLock;

use crate::domain::services::caddy::RunningCaddy;
use crate::domain::services::cloudflared;
use crate::domain::services::core::process::stop_service;
use crate::domain::services::error::{Result, ServiceError};
use crate::domain::services::{datastore, garage, php, reverb, typesense};
use crate::domain::settings::DevMode;
use crate::domain::settings::repository::{get_dev_mode, update_dev_mode};
use crate::domain::units::quadlet::Quadlet;
use crate::infra::podman::PodmanPort;
use crate::shared::constants::events;
use crate::shared::event_emitter::EventEmitter;
use crate::shared::events as typed_events;

use super::engine::{self, Platform};
use super::images;
use super::machine::{self, MachineState};
use super::model::{ModeStatus, ModeSwitchSteps, NativeStopHandles, ProjectSwitchSteps, UnitPaths};
use super::projects;
use super::units;

/// Gets the current mode from settings.
///
/// A DB read failure is logged (not silently swallowed) before falling back to
/// the default, so a broken read does not pass unnoticed as a genuine Native mode.
pub async fn get_current_mode(pool: &SqlitePool) -> DevMode {
    match get_dev_mode(pool).await {
        Ok(mode) => mode,
        Err(e) => {
            log::warn!("[Mode] Failed to read dev mode, falling back to default: {e}");
            DevMode::default()
        }
    }
}

/// Gets the complete mode status for the frontend.
pub async fn get_mode_status(
    podman: &impl PodmanPort,
    platform: Platform,
    unit_paths: Option<&UnitPaths>,
    caddy_running: &RwLock<Option<RunningCaddy>>,
    pool: &SqlitePool,
) -> Result<ModeStatus> {
    let current_mode = get_current_mode(pool).await;
    let caddy_running = caddy_running.read().await.is_some();

    let podman_status = engine::detect(podman, platform).await;
    // The Machine is only worth observing when the Engine makes the Container
    // mode available; a failed observation degrades to "unknown", it does not
    // fail the whole status.
    let machine = if podman_status.unavailable_reason.is_none() {
        match machine::observe(podman).await {
            Ok(state) => Some(state),
            Err(e) => {
                log::warn!("[Mode] Machine observation failed: {e}");
                None
            }
        }
    } else {
        None
    };

    // The Units only run in Container mode on a running Machine; anywhere
    // else the ssh probe would only add noise and latency. Unresolvable
    // host paths (`None`) degrade the same way: the rest of the status does
    // not depend on them. Unreadable reference copies degrade to the static
    // catalog: the project pods vanish from the panel, the rest stays.
    let units = match unit_paths {
        Some(paths)
            if current_mode == DevMode::Container && machine == Some(MachineState::Running) =>
        {
            let observed = observable_units(paths).unwrap_or_else(|e| {
                log::warn!("[Mode] Deposited pods unreadable, observing the catalog alone: {e}");
                units::delivered_units()
                    .into_iter()
                    .map(|unit| units::ObservableUnit {
                        unit,
                        desired_active: true,
                    })
                    .collect()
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
        current_mode,
        podman: podman_status,
        machine,
        units,
        caddy_running,
        startup_reconciliation_error: None,
        image_pull_progress: None,
    })
}

/// Every Unit the dashboard observes and whose journal is readable: the
/// static catalog plus the deposited project pods, derived from the host
/// reference copies alone — no database resolution, so a deleted project's
/// still-deposited pod stays visible and its logs reachable. Member files
/// are not listed: the pod's service drives them. Each Unit carries whether
/// it is MEANT to run — always for the catalog, the `[Install]` presence of
/// the deposited file for a pod — so the dashboard can paint a deliberately
/// switched-off pod as normal instead of failed (review of PR #63).
pub fn observable_units(unit_paths: &UnitPaths) -> Result<Vec<units::ObservableUnit>> {
    let mut observable: Vec<units::ObservableUnit> = units::delivered_units()
        .into_iter()
        .map(|unit| units::ObservableUnit {
            unit,
            desired_active: true,
        })
        .collect();
    for unit in projects::deposited_pod_units(&unit_paths.reference_dir)? {
        // The deposited file itself says whether THIS pod is meant to run
        // — no identity arbitration here: a ghost pod that still runs is
        // exactly what the observation must show. An unreadable copy is
        // ISOLATED: only that pod drops from the observation (with a
        // warning), where failing the whole read would blind the dashboard
        // to — and refuse the logs of — every other, healthy project until
        // the one damaged file is repaired (review of PR #63).
        let file = unit_paths.reference_dir.join(unit.file_name());
        let desired_active = match std::fs::read_to_string(&file) {
            Ok(content) => content.lines().any(|line| line.trim() == "[Install]"),
            Err(e) => {
                log::warn!(
                    "[Mode] Pod reference copy {} unreadable, its pod is not observed: {e}",
                    file.display()
                );
                continue;
            }
        };
        observable.push(units::ObservableUnit {
            unit,
            desired_active,
        });
    }
    Ok(observable)
}

/// Stop of everything the Machine reconcile may have cold-booted (Units a
/// previous Container session left enabled), issued right after the
/// reconcile of a Native-to-Container switch: the natives still run, and
/// the two stacks must not fight over ports for the duration of the
/// pre-pull — nor survive a refused switch. A failure refuses the switch
/// (nothing is mutated at this point): continuing into the potentially
/// long pull with the containers verifiably NOT stopped would leave both
/// stacks running side by side, and a later refusal would leave them that
/// way for good (review of PR #63).
async fn stop_cold_booted_units(
    podman: &impl PodmanPort,
    unit_paths: &UnitPaths,
    pool: &SqlitePool,
    pods: &[projects::ProjectPod],
) -> Result<()> {
    let mut booted = units::delivered_units();
    booted.extend(pods.iter().flat_map(projects::ProjectPod::units));
    // Reference-only pods (a deleted or skipped project) boot too: derive
    // them from the copies, exactly like the Native switch does; unreadable
    // copies mean the boot inventory is unknowable, refuse likewise. The
    // database- and tombstone-derived identities join too: a remote-only
    // enabled pod — its copy never landed, its project possibly deleted or
    // skipped for a missing tree — boots with the Machine and must not run
    // beside the natives for the whole pull (review of PR #63).
    let mut known: std::collections::HashSet<String> =
        booted.iter().map(Quadlet::service_name).collect();
    for unit in projects::deposited_pod_units(&unit_paths.reference_dir)?
        .into_iter()
        .chain(projects::database_pod_units(pool).await?)
        .chain(projects::tombstoned_pod_units(&unit_paths.reference_dir)?)
    {
        if known.insert(unit.service_name()) {
            booted.push(unit);
        }
    }
    units::stop_units_tolerant(podman, &booted).await
}

/// Switches to the Container mode.
///
/// 1. Verify the Engine makes the Container mode available on `platform`
/// 2. Persist the mode so background tasks see it
/// 3. Stop every native service except the Proxy local
/// 4. Reconcile the default Machine (create it when absent, start it when
///    stopped, reuse it as is otherwise)
/// 5. Resolve the project pods from the database (allocating published
///    ports on first switch, refusing a PHP version without FrankenPHP
///    image) and probe a real write through the shared mount at every
///    project path (ADR 0014); a failure refuses the switch
/// 6. Remove the stale member Units (a service the `.env` no longer asks
///    for), then deposit the Units — static catalog and project pods,
///    reference copies included — and start the standalone containers
/// 7. Explicitly start the pods whose desired state is on: a daemon-reload
///    never starts anything, and the switch is a user gesture (ADR 0017)
/// 8. Regenerate the Container mode Caddyfile and apply it to the Proxy local
/// 9. Emit mode:changed
pub async fn switch_to_container(
    podman: &impl PodmanPort,
    platform: Platform,
    unit_paths: &UnitPaths,
    pool: &SqlitePool,
    emitter: &EventEmitter,
    steps: &mut impl ModeSwitchSteps,
) -> Result<()> {
    info!("[Mode] Switching to Container mode...");

    engine::detect(podman, platform).await.require_available()?;

    // A refusal below only stops the cold-booted units when this is a real
    // Native-to-Container transition: the Machine reconcile of such a
    // switch may cold-boot previously enabled units against the running
    // natives. Re-run while already in Container mode (a retry after a
    // failed startup pre-pull), the running units ARE the deployment the
    // startup failure path deliberately preserved — a refused retry must
    // leave them running. An unreadable source mode refuses the switch up
    // front: either guess is wrong somewhere — assumed Container would
    // skip a real transition's cleanup, assumed Native would stop a live
    // retry's deployment.
    let from_native = match get_dev_mode(pool).await {
        Ok(mode) => mode == DevMode::Native,
        Err(e) => return Err(e.into()),
    };

    // Resolution runs before any mode mutation: an unresolvable project
    // (PHP version without image, unusable URL) refuses the switch while
    // everything still runs in Native mode.
    info!("[Mode] Resolving the project pods...");
    let pods = projects::resolve_project_pods(
        pool,
        &unit_paths.reference_dir,
        &unit_paths.php_settings_root,
        projects::ResolveScope::All,
    )
    .await?;

    info!("[Mode] Reconciling the default Machine...");
    // The Machine comes up before any mode mutation so the probes below can
    // refuse the switch with everything still running (tunnels included). A
    // cold boot may briefly start previously enabled units alongside the
    // natives — the port-conflict residue ADR 0017 already assumes for a
    // manual `podman machine start`; the explicit start below retries any
    // unit that lost that race.
    // The boot token brackets the switch's own kill window too: markers can
    // be current from before a stint in Native mode, and a switch killed
    // between this boot and its explicit start gestures would otherwise
    // leave the next Container launch nothing to replan (issue #67). The
    // switch's completion consumes it.
    machine::reconcile_for_switch(podman, emitter, Some(&unit_paths.reference_dir)).await?;

    if from_native {
        // A stopped Machine keeps its Quadlets enabled and the reconcile
        // may have cold-booted them against the still-running natives:
        // they are stopped right away, before the potentially long
        // pre-pull — the two stacks must not run together for the duration
        // of a download, fighting over the same ports. The switch starts
        // everything back after the natives stop, and a refusal below now
        // leaves nothing running against them either. On a Container-mode
        // retry the running units ARE the deployment: nothing is stopped.
        stop_cold_booted_units(podman, unit_paths, pool, &pods).await?;
    }

    // The pods whose applied marker does not record the current rendering,
    // known up front: the markers only advance in the start loop below.
    let needing: std::collections::HashSet<String> =
        projects::pods_needing_reconciliation(&pods, &unit_paths.reference_dir)
            .into_iter()
            .map(|pod| pod.slug.clone())
            .collect();
    // A switched-off pod normally runs nothing — but a manual `systemctl
    // start` inside the Machine may have brought one up, and marking it
    // applied without a gesture would strand it on the old configuration
    // for good (review of PR #62). This first snapshot of the stale
    // disabled pods feeds ONLY the pre-pull batch: the gesture and the
    // marker are decided on a fresh observation after the deposit, like the
    // startup path — one started manually during the potentially long
    // pre-pull must not be marked applied on this stale snapshot. A failed
    // snapshot includes every stale disabled pod conservatively: the fresh
    // observation can recover and report one active, and its try-restart
    // must not fall back on the implicit pull.
    let disabled_needing: Vec<&projects::ProjectPod> = pods
        .iter()
        .filter(|pod| !pod.enabled && needing.contains(&pod.slug))
        .collect();
    let prepull_active_disabled = observe_active_disabled(podman, &disabled_needing)
        .await
        .unwrap_or_else(|| {
            disabled_needing
                .iter()
                .map(|pod| pod.slug.clone())
                .collect()
        });

    info!("[Mode] Pre-pulling the pinned images...");
    // Every image the switch is about to run — the static catalog, the
    // switched-on pods and the stale disabled pods still active — is made
    // present explicitly, with progress, while everything still runs
    // natively: neither the probe nor a Unit start may pull hundreds of
    // megabytes implicitly, in silence, after the natives stopped
    // (ADR 0015). A stopped switched-off pod runs nothing; `Pull=missing`
    // stays the safety net if it is ever switched on.
    let mut running_units = units::delivered_units();
    running_units.extend(
        pods.iter()
            .filter(|pod| pod.enabled || prepull_active_disabled.contains(&pod.slug))
            .flat_map(projects::ProjectPod::units),
    );
    let images = images::pinned_images(&running_units);
    images::ensure_images_present(podman, &images, emitter).await?;

    // A `.env` can be edited during the potentially long pull — no lock
    // serializes filesystem edits — and depositing the pre-edit snapshot
    // would pin obsolete credentials or members as applied (review of
    // PR #63): the snapshot is re-resolved after the pull, and images the
    // fresh spec newly requires are pulled too, until it settles (a spec
    // that keeps moving gives up).
    let mut ensured: std::collections::HashSet<String> = images
        .iter()
        .map(crate::domain::units::model::PinnedImage::reference)
        .collect();
    drop(pods);
    let mut rounds = 0;
    let pods = loop {
        rounds += 1;
        if rounds > 3 {
            return Err(ServiceError::InvalidInput(
                "the project configuration kept changing while the images were being pulled; retry"
                    .into(),
            ));
        }
        let fresh = projects::resolve_project_pods(
            pool,
            &unit_paths.reference_dir,
            &unit_paths.php_settings_root,
            projects::ResolveScope::All,
        )
        .await?;
        let mut fresh_units = units::delivered_units();
        // Only pods the switch will actually RUN pull here: enabled ones,
        // and the stale disabled pods observed active before the pull —
        // whose try-restart must never fall back on the implicit
        // Pull=missing. A disabled pod merely needing reconciliation (a
        // watcher project's first deposit, an inactive stale one) gets no
        // gesture beyond its marker, and one started DURING the pull is
        // deferred: pulling their images would refuse the whole switch on
        // an unavailable registry for workloads nothing starts (review of
        // PR #63).
        fresh_units.extend(
            fresh
                .iter()
                .filter(|pod| pod.enabled || prepull_active_disabled.contains(&pod.slug))
                .flat_map(projects::ProjectPod::units),
        );
        let missing: Vec<crate::domain::units::model::PinnedImage> =
            images::pinned_images(&fresh_units)
                .into_iter()
                .filter(|image| !ensured.contains(&image.reference()))
                .collect();
        if missing.is_empty() {
            break fresh;
        }
        images::ensure_images_present(podman, &missing, emitter).await?;
        ensured.extend(
            missing
                .iter()
                .map(crate::domain::units::model::PinnedImage::reference),
        );
    };
    // Notified once EVERY image the settled fresh snapshot requires landed,
    // not on the switch's `Ok`: the completed switch may still surface a
    // post-pull failure, and a stale startup pre-pull error must not
    // outlive the successful download. Never earlier — a failed fresh
    // re-resolution or a failed pull for the fresh spec returns above, and
    // clearing the pending startup error (or advancing the generation, so
    // a concurrent startup failure reads as superseded) before that point
    // would leave Container mode reporting a clean reconciliation that
    // never ran (review of PR #63).
    steps.images_ready().await;
    // The reconciliation set follows the fresh snapshot.
    let needing: std::collections::HashSet<String> =
        projects::pods_needing_reconciliation(&pods, &unit_paths.reference_dir)
            .into_iter()
            .map(|pod| pod.slug.clone())
            .collect();
    let disabled_needing: Vec<&projects::ProjectPod> = pods
        .iter()
        .filter(|pod| !pod.enabled && needing.contains(&pod.slug))
        .collect();

    info!("[Mode] Probing real writes through the shared mounts...");
    // Only the pods about to run: a switched-off pod writes nothing, and its
    // probe would pay an image pull for a project the switch does not start.
    // A stale disabled pod observed active IS about to run — its try-restart
    // below recycles it onto the freshly resolved image, which must pass the
    // real shared-mount write check like any workload the switch starts
    // (review of PR #63). The pre-pull observation is the conservative
    // superset of the decisive one taken after the deposit. One grouped
    // probe for them all (issue #58).
    let probe_targets: Vec<&projects::ProjectPod> = pods
        .iter()
        .filter(|pod| {
            pod.enabled
                || (needing.contains(&pod.slug) && prepull_active_disabled.contains(&pod.slug))
        })
        .collect();
    steps.probe_project_writes(&probe_targets).await?;

    update_dev_mode(pool, DevMode::Container).await?;

    info!("[Mode] Stopping native services (the Proxy local stays)...");
    steps.stop_native_services().await;

    // No failure past this point may leave the switch half done (mode
    // persisted, natives stopped, proxy still native): the switch completes
    // — proxy applied, mode change emitted — and the first failure, a
    // broken Unit or an unreachable Machine alike, then surfaces to the
    // caller so the UI can name it instead of reporting a clean switch.
    let mut first_unit_failure: Option<ServiceError> = None;

    // A past release's Units that this one no longer delivers go first:
    // Mailpit's container republishes the ports of the native binary that
    // now serves both modes (ADR 0025), and nothing else would ever take
    // its deposited file away. Best-effort like the rest of the rollout —
    // the switch completes, the failure surfaces.
    if let Err(failure) = units::remove_retired_units(podman, &unit_paths.reference_dir).await {
        log::warn!("[Mode] Removing the retired Units failed, the switch continues: {failure}");
        first_unit_failure.get_or_insert(failure);
    }

    // A project deleted while its Units were deposited left a pod that
    // would keep running and come back at every Machine boot: the orphan
    // files go before the redeposit (review of PR #59). Best-effort like
    // the rest of the rollout — the switch completes, the failure surfaces.
    let mut ghost_blocked: std::collections::HashSet<String> = std::collections::HashSet::new();
    match projects::remove_orphan_project_units(podman, pool, &unit_paths.reference_dir).await {
        Ok(_) => {}
        Err(failure) => {
            log::warn!(
                "[Mode] Removing the orphan project Units failed, the switch continues: {failure}"
            );
            first_unit_failure.get_or_insert(failure);
            // A living slug still held by a deleted project's ghost must
            // neither be redeposited nor driven: overwriting the identity
            // file would adopt the possibly still-running ghost pod as the
            // living project's, and later sweeps could never stop it
            // (review of PR #63).
            match projects::ghost_held_living_slugs(pool, &unit_paths.reference_dir).await {
                Ok(blocked) => ghost_blocked = blocked,
                Err(e) => {
                    // The guard itself cannot be computed: failing open
                    // would deposit over an unremoved ghost's identity copy
                    // and adopt its workload for good. Every resolved slug
                    // is blocked conservatively — the failure already
                    // surfaced, the next switch or launch retries (review
                    // of PR #63).
                    log::warn!("[Mode] Ghost-held slugs not computed, every pod blocked: {e}");
                    ghost_blocked = pods.iter().map(|pod| pod.slug.clone()).collect();
                }
            }
        }
    }

    // Stale members go before the deposit and the pod starts: a service the
    // .env no longer asks for must not restart with its pod. The pods whose
    // stale members could not be removed get no service gesture and no
    // marker below — starting them would bring the old member back up
    // alongside its replacement on the same port (review of PR #63).
    let stale = projects::stale_member_units(&pods, &unit_paths.reference_dir);
    let mut stale_blocked: std::collections::HashSet<String> = std::collections::HashSet::new();
    if !stale.is_empty() {
        info!("[Mode] Removing the stale project member Units...");
        if let Err(failure) = units::remove_units(podman, &stale, &unit_paths.reference_dir).await {
            log::warn!("[Mode] Removing the stale members failed, the switch continues: {failure}");
            first_unit_failure.get_or_insert(failure);
            stale_blocked = pods
                .iter()
                .filter(|pod| {
                    !projects::stale_member_units(
                        std::slice::from_ref(pod),
                        &unit_paths.reference_dir,
                    )
                    .is_empty()
                })
                .map(|pod| pod.slug.clone())
                .collect();
        }
    }

    info!("[Mode] Depositing and starting the Units...");
    let mut all_units = units::delivered_units();
    for pod in &pods {
        if ghost_blocked.contains(&pod.slug) {
            log::warn!(
                "[Mode] Pod {}'s slug is still held by a ghost: deposit skipped",
                pod.slug
            );
            continue;
        }
        // An enabled pod whose stale members survive is not redeposited
        // either: its fresh `[Install]` definition beside the survivor
        // would be started by a Machine reboot on the same port — skipping
        // only the service gesture is not enough (review of PR #63). A
        // disabled deposit stays safe: nothing starts it at boot.
        if pod.enabled && stale_blocked.contains(&pod.slug) {
            log::warn!(
                "[Mode] Pod {}'s stale members not removed: its enabled deposit is skipped",
                pod.slug
            );
            continue;
        }
        all_units.extend(pod.units());
    }
    // The file names whose rollout failed: a pod owning any of them must
    // not be marked applied below — its restart may have recycled the
    // surviving old definition. A broken boundary means nothing verifiably
    // landed at all.
    let mut failed_files: Option<std::collections::HashSet<String>> = None;
    // The pre-pull above already succeeded, or the switch was refused: the
    // starts never fall back on an implicit pull.
    match units::deposit_and_start(podman, &all_units, &unit_paths.reference_dir, None).await {
        Ok(mut outcome) => {
            if let Some(failure) = outcome.first_failure.take() {
                log::warn!("[Mode] The deposit failed, the switch continues: {failure}");
                first_unit_failure.get_or_insert(failure);
            }
            failed_files = Some(outcome.failed_files);
        }
        Err(boundary) => {
            log::warn!("[Mode] The deposit failed, the switch continues: {boundary}");
            first_unit_failure.get_or_insert(boundary);
        }
    }

    // The decisive observation of the stale disabled pods, taken after the
    // deposit: one started manually during the potentially long pre-pull is
    // recycled below instead of being marked applied on the first snapshot
    // — its images were not in the batch, the try-restart falls back on the
    // `Pull=missing` net. `None` when the observation failed: their markers
    // then stay behind and the next gesture retries.
    let active_disabled = observe_active_disabled(podman, &disabled_needing).await;

    info!("[Mode] Starting the switched-on project pods...");
    // Whether the shared network's rendering verifiably landed: every pod
    // declares Network=fadogen.network, so a gesture against a missing or
    // stale network definition could stop a working pod and fail to bring
    // it back — gated exactly like the startup rollout (review of PR #63).
    let shared_network_deposited = failed_files.as_ref().is_some_and(|failed| {
        use crate::domain::units::quadlet::Quadlet;
        !failed.contains(&crate::domain::units::catalog::fadogen_network().file_name())
    });
    // The pods whose applied marker does not record the current rendering
    // are restarted, never merely started: a cold boot may have brought
    // them up on the previous configuration, and `start` on an active
    // service reloads nothing. The marker only advances on success, so a
    // failed gesture is retried by the next switch or launch. Each pod is
    // classified first, the gestures then run grouped per verb (issue #58)
    // and the per-pod bookkeeping consumes the attributed outcomes in the
    // same pod order the sequential loop used.
    let mut pending_gestures: Vec<(&projects::ProjectPod, PodGesture, bool)> = Vec::new();
    for pod in &pods {
        if ghost_blocked.contains(&pod.slug) {
            continue;
        }
        if stale_blocked.contains(&pod.slug) {
            log::warn!(
                "[Mode] Pod {}'s stale members not removed, gesture skipped",
                pod.slug
            );
            continue;
        }
        // Only a pod whose every Unit verifiably landed may be marked
        // applied; anything else is retried by the next switch or launch.
        let fully_deposited = failed_files.as_ref().is_some_and(|failed| {
            pod.units()
                .iter()
                .all(|unit| !failed.contains(&unit.file_name()))
        });
        // A pod with any Unit that did not verifiably reach both the
        // Machine and the host copy gets no service gesture: a restart
        // would recycle it onto a mixed specification, and a first-time
        // member whose remote file landed without its copy would escape
        // every host-copy-driven cleanup (review of PR #63). Each failed
        // file is re-pinned to its surviving copy or removed remotely,
        // exactly like the per-project gesture does; the failure already
        // surfaced, the next switch or launch retries whole.
        if !fully_deposited {
            let failed_units: Vec<crate::domain::units::model::Unit> = match &failed_files {
                Some(failed) => pod
                    .units()
                    .into_iter()
                    .filter(|unit| failed.contains(&unit.file_name()))
                    .collect(),
                None => pod.units(),
            };
            log::warn!(
                "[Mode] Pod {}'s deposit did not fully land: repaired, no service gesture",
                pod.slug
            );
            if let Err(failure) = repair_unrecorded_units(podman, unit_paths, &failed_units).await {
                log::warn!("[Mode] Repair of {} failed: {failure}", pod.slug);
                first_unit_failure.get_or_insert(failure);
            }
            // An enabled pod skipped here may carry a CURRENT marker (a
            // previously enabled pod, stopped since the Machine kept
            // running): with the inventory repaired and the marker current,
            // the next launch would see nothing to retry and the project
            // would stay down for good. Cleared, so startup's inactive
            // -enabled retry picks it up (review of PR #63).
            if pod.enabled
                && let Err(e) = projects::clear_applied_marker(&unit_paths.reference_dir, &pod.slug)
            {
                // Chained like the start-failure branch: a marker surviving
                // the skipped gesture would exclude the down pod from every
                // relaunch's retry once the in-memory error dies with the
                // process (review of PR #63).
                log::warn!("[Mode] Applied marker of {} not invalidated: {e}", pod.slug);
                let invalidation = format!(
                    "the applied marker of {} could not be invalidated: {e}",
                    pod.slug
                );
                first_unit_failure = Some(match first_unit_failure.take() {
                    Some(original) => {
                        ServiceError::InitFailed(format!("{original}; {invalidation}"))
                    }
                    None => ServiceError::InitFailed(invalidation),
                });
            }
            continue;
        }
        if !shared_network_deposited {
            // The pod's own Units landed but the shared network did not:
            // no gesture and no marker — an enabled pod's current marker is
            // invalidated so the next launch retries it (review of PR #63).
            log::warn!(
                "[Mode] Shared network not deposited, {}'s gesture skipped",
                pod.slug
            );
            if pod.enabled
                && let Err(e) = projects::clear_applied_marker(&unit_paths.reference_dir, &pod.slug)
            {
                // Chained like the start-failure branch: a marker surviving
                // the skipped gesture would exclude the down pod from every
                // relaunch's retry once the in-memory error dies with the
                // process (review of PR #63).
                log::warn!("[Mode] Applied marker of {} not invalidated: {e}", pod.slug);
                let invalidation = format!(
                    "the applied marker of {} could not be invalidated: {e}",
                    pod.slug
                );
                first_unit_failure = Some(match first_unit_failure.take() {
                    Some(original) => {
                        ServiceError::InitFailed(format!("{original}; {invalidation}"))
                    }
                    None => ServiceError::InitFailed(invalidation),
                });
            }
            continue;
        }
        if !pod.enabled {
            if !needing.contains(&pod.slug) {
                continue;
            }
            match &active_disabled {
                None => {
                    // Unobservable: the marker stays behind and the stale
                    // pod may keep running its old configuration — recorded,
                    // or the switch would report clean and the advertised
                    // same-mode retry would be disabled while the
                    // reconciliation is deliberately pending (review of
                    // PR #63).
                    first_unit_failure.get_or_insert(ServiceError::InitFailed(format!(
                        "the stale switched-off pod {} could not be observed; its                          reconciliation is deferred",
                        pod.slug
                    )));
                    continue;
                }
                Some(active) if !active.contains(&pod.slug) => {
                    // Nothing runs in this switched-off pod: its next start
                    // reads the freshly deposited files. Database work
                    // remains pending until that start. A failed write SURFACES —
                    // reporting a clean switch would clear pending errors
                    // while the stale marker keeps demanding reconciliation
                    // (review of PR #63).
                    if let Err(e) =
                        super::database::finish(podman, &unit_paths.reference_dir, pod).await
                    {
                        steps
                            .database_reconciliation_failed(&pod.project_id, &e)
                            .await;
                        log::warn!(
                            "[Mode] Reconciliation of {} did not complete: {e}",
                            pod.slug
                        );
                        first_unit_failure.get_or_insert(ServiceError::InitFailed(format!(
                            "the reconciliation of {} did not complete: {e}",
                            pod.slug
                        )));
                    }
                    continue;
                }
                // A pod started manually DURING the pre-pull was inactive
                // at the probe-set snapshot: never probed, its images
                // possibly outside the batch, its try-restart would run an
                // unvalidated workload. The marker stays behind and the
                // next switch — which will observe it active up front,
                // pull and probe it — reconciles it (review of PR #63).
                Some(_) if !prepull_active_disabled.contains(&pod.slug) => {
                    log::warn!(
                        "[Mode] Pod {} started during the pull: not probed, gesture deferred",
                        pod.slug
                    );
                    // Deferred, deliberately — but pending: without a
                    // recorded failure the switch would report clean and
                    // the same-mode retry that completes this deferral
                    // would be disabled (review of PR #63).
                    first_unit_failure.get_or_insert(ServiceError::InitFailed(format!(
                        "pod {} was started during the image pull and its reconciliation                          is deferred to the next Container retry",
                        pod.slug
                    )));
                    continue;
                }
                // A manually started stale pod falls through to the
                // reconciliation restart below, exactly like an enabled one.
                Some(_) => {}
            }
        }
        let gesture = if !pod.enabled {
            if pod.replayed_off {
                PodGesture::ReplayedOffStop
            } else {
                // A stale disabled pod observed active: the observation is
                // a snapshot and the image pre-pull sat in between, so the
                // pod is recycled only if it still runs at the moment of
                // the gesture — `try-restart` must never revive it against
                // its desired state.
                PodGesture::TryRestart
            }
        } else if needing.contains(&pod.slug) {
            PodGesture::Restart
        } else {
            PodGesture::Start
        };
        pending_gestures.push((pod, gesture, fully_deposited));
    }

    // One grouped `systemctl` per verb instead of one ssh per pod (issue
    // #58): the grouped call's per-service attribution feeds the exact
    // bookkeeping the sequential loop ran.
    let mut gesture_results: std::collections::HashMap<String, Result<()>> =
        std::collections::HashMap::new();
    for kind in [
        PodGesture::Start,
        PodGesture::Restart,
        PodGesture::TryRestart,
    ] {
        let bucket: Vec<&projects::ProjectPod> = pending_gestures
            .iter()
            .filter(|(_, gesture, _)| *gesture == kind)
            .map(|(pod, _, _)| *pod)
            .collect();
        if bucket.is_empty() {
            continue;
        }
        let services: Vec<String> = bucket.iter().map(|pod| pod.pod_service()).collect();
        let attributed = match kind {
            PodGesture::Start => units::start_services_attributed(podman, &services).await,
            PodGesture::Restart => units::restart_services_attributed(podman, &services).await,
            PodGesture::TryRestart => {
                units::try_restart_services_attributed(podman, &services).await
            }
            PodGesture::ReplayedOffStop => unreachable!("stops are driven per pod below"),
        };
        match attributed {
            Ok(outcomes) => {
                for (pod, outcome) in bucket.iter().zip(outcomes) {
                    gesture_results.insert(pod.slug.clone(), outcome);
                }
            }
            Err(boundary) => {
                // The sequential loop hit the same boundary once per pod:
                // each pod's bookkeeping still sees an unavailable Machine.
                let detail = match &boundary {
                    ServiceError::MachineUnavailable(detail) => detail.clone(),
                    other => other.to_string(),
                };
                for pod in bucket {
                    gesture_results.insert(
                        pod.slug.clone(),
                        Err(ServiceError::MachineUnavailable(detail.clone())),
                    );
                }
            }
        }
    }
    for (pod, gesture, _) in &pending_gestures {
        if *gesture != PodGesture::ReplayedOffStop {
            continue;
        }
        // This OFF replays a failed explicit gesture whose stop never ran:
        // the pod is STOPPED, not recycled — a try-restart would leave the
        // workload running under a freshly written OFF copy and marker
        // (review of PR #63). Rare by construction, driven per pod.
        let stopped =
            units::stop_units_tolerant(podman, std::slice::from_ref(&pod.pod_unit())).await;
        let result = match stopped {
            Ok(()) => {
                // A token that cannot be consumed folds into the result:
                // marking the pod applied over it would repeat this stop at
                // every reconciliation while the recovery error reads
                // resolved (review of PR #63).
                projects::clear_stop_pending(&unit_paths.reference_dir, &pod.slug).map_err(|e| {
                    ServiceError::InitFailed(format!(
                        "the stop-pending token of {} could not be consumed: {e}",
                        pod.slug
                    ))
                })
            }
            Err(e) => Err(e),
        };
        gesture_results.insert(pod.slug.clone(), result);
    }
    for (pod, _, fully_deposited) in &pending_gestures {
        let pod = *pod;
        let fully_deposited = *fully_deposited;
        let Some(result) = gesture_results.remove(pod.slug.as_str()) else {
            continue;
        };
        match result {
            Ok(()) => {
                // A failed write SURFACES, like the per-project and startup
                // paths: a clean switch would clear the project's pending
                // error while every later launch restarts the healthy pod
                // against the same silent failure (review of PR #63).
                if fully_deposited
                    && let Err(e) =
                        super::database::finish(podman, &unit_paths.reference_dir, pod).await
                {
                    steps
                        .database_reconciliation_failed(&pod.project_id, &e)
                        .await;
                    log::warn!(
                        "[Mode] Reconciliation of {} did not complete: {e}",
                        pod.slug
                    );
                    first_unit_failure.get_or_insert(ServiceError::InitFailed(format!(
                        "the reconciliation of {} did not complete: {e}",
                        pod.slug
                    )));
                }
            }
            Err(failure) => {
                log::warn!(
                    "[Mode] Pod {} failed, the switch continues: {failure}",
                    pod.slug
                );
                first_unit_failure.get_or_insert(failure);
                // A failed start of an enabled pod whose marker was already
                // current would survive the relaunch unseen: the inventory
                // is complete, `needing` excludes the pod, and the launch
                // retry is reserved for marker-less pods. Cleared, so the
                // next launch retries the start (review of PR #63).
                if pod.enabled
                    && let Err(e) =
                        projects::clear_applied_marker(&unit_paths.reference_dir, &pod.slug)
                {
                    // Chained like the per-project gesture: a marker
                    // surviving the failed start would exclude the down pod
                    // from every relaunch's retry (review of PR #63).
                    log::warn!("[Mode] Applied marker of {} not invalidated: {e}", pod.slug);
                    let invalidation = format!(
                        "the applied marker of {} could not be invalidated: {e}",
                        pod.slug
                    );
                    first_unit_failure = Some(match first_unit_failure.take() {
                        Some(original) => {
                            ServiceError::InitFailed(format!("{original}; {invalidation}"))
                        }
                        None => ServiceError::InitFailed(invalidation),
                    });
                }
            }
        }
    }

    info!("[Mode] Applying the Container mode Caddyfile to the Proxy local...");
    if let Err(failure) = steps.apply_local_proxy(DevMode::Container).await {
        log::warn!("[Mode] Applying the Container proxy failed, the switch continues: {failure}");
        first_unit_failure.get_or_insert(failure);
    }

    emitter.emit_serialized(events::MODE_CHANGED, &typed_events::ModeChanged);

    info!("[Mode] Switched to Container mode");
    first_unit_failure.map_or(Ok(()), Err)
}

/// The service gesture the Container switch owes one pod, decided per pod
/// during classification and executed grouped per verb (issue #58).
#[derive(Clone, Copy, PartialEq, Eq)]
enum PodGesture {
    /// `start`: an enabled pod whose configuration is already applied.
    Start,
    /// `restart`: an enabled pod needing reconciliation (ADR 0015).
    Restart,
    /// `try-restart`: a stale disabled pod observed active.
    TryRestart,
    /// The replayed stop of a failed explicit OFF gesture (stop-pending).
    ReplayedOffStop,
}

/// The full container stop list of a Native transition: static catalog,
/// reference-derived pods, and the database- and tombstone-derived
/// identities a remote-only deposit may have left (review of PR #63).
async fn native_stop_list(
    unit_paths: &UnitPaths,
    pool: &SqlitePool,
) -> Result<Vec<crate::domain::units::model::Unit>> {
    let mut stop_list = units::delivered_units();
    stop_list.extend(projects::deposited_pod_units(&unit_paths.reference_dir)?);
    let mut seen: std::collections::HashSet<String> =
        stop_list.iter().map(Quadlet::file_name).collect();
    for unit in projects::database_pod_units(pool).await? {
        if seen.insert(unit.file_name()) {
            stop_list.push(unit);
        }
    }
    for unit in projects::tombstoned_pod_units(&unit_paths.reference_dir)? {
        if seen.insert(unit.file_name()) {
            stop_list.push(unit);
        }
    }
    Ok(stop_list)
}

/// Retries the container stop a past Native switch could not complete,
/// when its durable token stands: the Native launch path calls this — the
/// in-memory failure died with the process, and nothing else would stop
/// the container workload still running beside the natives (review of
/// PR #63). Best-effort: the token survives another failure and the next
/// launch retries again.
pub async fn retry_pending_native_stop(
    podman: &impl PodmanPort,
    unit_paths: &UnitPaths,
    pool: &SqlitePool,
) -> Option<ServiceError> {
    match projects::native_stop_pending(&unit_paths.reference_dir) {
        Ok(false) => return None,
        Ok(true) => {}
        // Indeterminate reads as PENDING: skipping the only retry would
        // leave both stacks running with no Native-mode signal, while an
        // extra tolerant stop is harmless (review of PR #63).
        Err(e) => {
            log::warn!("[Mode] Native-stop token unreadable, retrying the stop anyway: {e}");
        }
    }
    let stop_list = match native_stop_list(unit_paths, pool).await {
        Ok(list) => list,
        Err(e) => {
            log::warn!("[Mode] Pending native stop not retried: {e}");
            return Some(e);
        }
    };
    match units::stop_units_tolerant(podman, &stop_list).await {
        // A token that cannot be consumed folds into the replay result,
        // like the project stop-pending paths fold theirs: left silent,
        // every later Native launch would repeat the stop — and could kill
        // an enabled pod the developer manually started meanwhile, long
        // after the original transition was repaired (review of PR #63).
        Ok(()) => match projects::clear_native_stop_pending(&unit_paths.reference_dir) {
            Ok(()) => {
                log::info!("[Mode] Pending native stop completed");
                None
            }
            Err(e) => {
                log::warn!("[Mode] Native-stop token not consumed: {e}");
                Some(ServiceError::InitFailed(format!(
                    "the pending native stop completed but its token could not be consumed: {e}"
                )))
            }
        },
        // Surfaced by the caller before the natives start: the container
        // workload is still running beside them, and the Native status now
        // carries the reconciliation slot (review of PR #63). Same
        // arbitration as the switch: a Machine that is not Running holds no
        // port — benign, the token kept for a future replay without a
        // false current failure (review of PR #63).
        Err(e) => match machine::observe(podman).await {
            Ok(state) if state != MachineState::Running => {
                log::info!(
                    "[Mode] Machine not running ({state:?}), the pending stop stays benign: {e}"
                );
                None
            }
            _ => {
                log::warn!("[Mode] Pending native stop failed again, kept for retry: {e}");
                Some(e)
            }
        },
    }
}

/// Switches to the Native mode.
///
/// 1. Persist the mode so background tasks see it
/// 2. Stop Fadogen's Units — deposited project pods included — without ever
///    touching the Machine or the deposited files: the desired state stays
///    in the `[Install]` sections, so coming back finds the exact state
///    (ADR 0017). Best-effort: an unreachable Machine means nothing is
///    holding the ports anyway
/// 3. Regenerate the native Caddyfile and apply it to the Proxy local
/// 4. Start the native services back
/// 5. Emit mode:changed
pub async fn switch_to_native(
    podman: &impl PodmanPort,
    unit_paths: &UnitPaths,
    pool: &SqlitePool,
    emitter: &EventEmitter,
    steps: &mut impl ModeSwitchSteps,
) -> Result<()> {
    info!("[Mode] Switching to Native mode...");

    // The stop list is derived before committing anything: unreadable
    // references mean the deposited pods are unknowable, and switching
    // anyway would leave them running against the native services.
    let stop_list = native_stop_list(unit_paths, pool).await?;

    update_dev_mode(pool, DevMode::Native).await?;

    // The Container reconciliation is not the only path that meets a
    // surviving mailpit.container — a launch whose pre-pull failed never
    // reached it — and the native Mailpit this switch starts back would
    // find its ports taken (ADR 0025). It goes before the stop, and its
    // failure is arbitrated like one: a Machine that is not running holds
    // no port.
    let retired_failure = match units::remove_retired_units(podman, &unit_paths.reference_dir).await
    {
        Ok(()) => None,
        Err(e) => match machine::observe(podman).await {
            Ok(state) if state != MachineState::Running => {
                log::info!(
                    "[Mode] Machine not running ({state:?}), the retired Units hold nothing: {e}"
                );
                None
            }
            _ => {
                log::warn!("[Mode] Removing the retired Units failed, the switch continues: {e}");
                Some(e)
            }
        },
    };

    info!("[Mode] Stopping the Units (the Machine stays untouched)...");
    // Best-effort: an unreachable Machine holds no ports, and a genuinely
    // stuck Unit surfaces as PortInUse when a native service rebinds.
    // Stopping never disables: nothing here touches the deposited files or
    // the desired state kept in systemd (ADR 0017). The deposited project
    // pods are stopped too, or they would keep their published ports.
    // A GENUINE stop refusal carries into the switch result: a container
    // pod that failed to stop keeps running beside the native services —
    // the switch still completes its recovery steps, then surfaces it. An
    // unreachable Machine stays benign: it holds no ports, and a stuck
    // Unit would surface as PortInUse anyway (review of PR #63).
    let stop_failure = match units::stop_units_tolerant(podman, &stop_list).await {
        // A stale token surviving a SUCCESSFUL stop folds into the switch
        // result too: silently kept, every later Native launch would
        // replay the stop against pods the developer may have started
        // manually since (review of PR #63).
        Ok(()) => match projects::clear_native_stop_pending(&unit_paths.reference_dir) {
            Ok(()) => None,
            Err(e) => {
                log::warn!("[Mode] Native-stop token not consumed: {e}");
                Some(ServiceError::InitFailed(format!(
                    "the containers stopped but the native-stop token could not be consumed: {e}"
                )))
            }
        },
        Err(e @ ServiceError::MachineUnavailable(_)) => {
            log::warn!("[Mode] Machine unreachable for the stop, the natives start anyway: {e}");
            None
        }
        Err(e) => {
            // `podman machine ssh` against a stopped or deleted Machine
            // exits non-zero as a plain CommandOutput — indistinguishable
            // from a reachable systemctl refusal by variant alone. The
            // Machine state arbitrates: not Running, no container holds a
            // port and the failure is benign; Running (or unknowable), the
            // refusal surfaces — and a durable token makes the next Native
            // launch retry the stop, the mode being already persisted and
            // this error dying with the process (review of PR #63).
            match machine::observe(podman).await {
                Ok(state) if state != MachineState::Running => {
                    log::warn!(
                        "[Mode] Machine not running ({state:?}), the failed stop is benign: {e}"
                    );
                    None
                }
                _ => {
                    log::warn!(
                        "[Mode] Stopping the Units failed, the native services start anyway: {e}"
                    );
                    match projects::mark_native_stop_pending(&unit_paths.reference_dir) {
                        Ok(()) => Some(e),
                        Err(token) => {
                            // Nothing durable remembers the missing stop:
                            // chained, so the caller knows the retry does
                            // not survive a relaunch (review of PR #63).
                            log::warn!("[Mode] Native-stop token not written: {token}");
                            Some(ServiceError::InitFailed(format!(
                                "{e}; the native-stop token could not be written: {token}"
                            )))
                        }
                    }
                }
            }
        }
    };
    info!("[Mode] Applying the native Caddyfile to the Proxy local...");
    // Past the point of no return: a failing proxy application must not keep
    // the native services down — the switch completes and the failure then
    // surfaces to the caller.
    let mut first_failure: Option<ServiceError> = None;
    if let Some(failure) = retired_failure {
        first_failure.get_or_insert(failure);
    }
    if let Some(failure) = stop_failure {
        first_failure.get_or_insert(failure);
    }
    if let Err(failure) = steps.apply_local_proxy(DevMode::Native).await {
        log::warn!("[Mode] Applying the native proxy failed, the switch continues: {failure}");
        first_failure.get_or_insert(failure);
    }

    info!("[Mode] Starting native services...");
    steps.start_native_services().await;

    emitter.emit_serialized(events::MODE_CHANGED, &typed_events::ModeChanged);

    info!("[Mode] Switched to Native mode");
    first_failure.map_or(Ok(()), Err)
}

/// Switches one project on or off in Container mode: the per-project
/// interrupteur of ADR 0017. The desired state IS the `[Install]` section of
/// the deposited pod file, so the gesture is a redeposit:
///
/// - On: ensure the pod's pinned images are present (explicit pre-pull with
///   progress, ADR 0015), probe a real write through the shared mount
///   (ADR 0014), redeposit WITH `[Install]`, daemon-reload, then start the
///   pod's service — a daemon-reload never starts anything, and the toggle
///   is a user gesture exactly like the mode switch.
/// - Off: redeposit WITHOUT `[Install]`, daemon-reload, stop.
///
/// The mutations run under `mode_switch_lock` with the mode re-read below
/// it, but the lock is never held across the unbounded registry pull — a
/// Native switch gesture must not stay queued behind a slow download. The
/// project's Caddyfile is re-reconciled from the deposited state either way
/// (a switched-off project falls back to the 404 page), and like the mode
/// switch, a failure past the deposit completes the gesture before
/// surfacing.
/// Outcome of a per-project switch gesture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectSwitch {
    /// The gesture ran: deposits, service gesture and proxy reconciliation.
    Applied,
    /// The Container mode is not active (read under the mode switch lock):
    /// nothing was touched. The caller decides what that means — the UI
    /// command surfaces it as an error, the creation and update flows skip
    /// silently: a Native-mode project has no pod to drive, and treating
    /// the refusal as data keeps the decision and the gesture atomic under
    /// one lock acquisition (review of PR #63).
    NotInContainerMode,
    /// A `desired: None` gesture found no reference copy recorded for the
    /// project: nothing runs for it, nothing to reconcile.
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
}

/// Arbitrates a failure that struck while the gesture held NO lock (an
/// image pull, a write probe): the lock is reacquired and the same
/// mode/revision decisions the locked path makes apply — a completed
/// Native switch rejects the gesture (rolling its birth write back by
/// CAS), a newer gesture supersedes it (its failure must not recreate a
/// project error the newer success resolved), and only otherwise does the
/// original failure surface (review of PR #63).
async fn arbitrate_unlocked_failure(
    pool: &SqlitePool,
    mode_switch_lock: &tokio::sync::Mutex<()>,
    project_id: &str,
    birth_write: &Option<projects::BirthWrite>,
    failure: ServiceError,
) -> Result<ProjectSwitch> {
    let _guard = mode_switch_lock.lock().await;
    match get_dev_mode(pool).await {
        Ok(DevMode::Container) => {}
        Ok(_) => {
            if let Some(write) = birth_write {
                projects::rollback_birth_state(pool, project_id, write).await?;
            }
            return Ok(ProjectSwitch::NotInContainerMode);
        }
        // The mode itself is unknowable: the original failure is the story.
        Err(_) => return Err(failure),
    }
    if let Some(write) = birth_write
        && projects::birth_state(pool, project_id).await?.1 != write.revision
    {
        return Err(ServiceError::GestureSuperseded);
    }
    Err(failure)
}

pub async fn switch_project(
    handles: &ModeHandles<'_, impl PodmanPort>,
    project_id: &str,
    desired: Option<bool>,
    steps: &mut impl ProjectSwitchSteps,
) -> Result<ProjectSwitch> {
    let &ModeHandles {
        podman,
        unit_paths,
        pool,
        emitter,
        mode_switch_lock,
    } = handles;
    // The spec is always resolved UNDER the lock, but the pull of a missing
    // image and the write probe run outside it — a Native switch gesture
    // must not stay queued behind a slow registry. Both can take a while,
    // so the resolution is redone every time the lock is re-acquired: a PHP
    // version or .env change landing meanwhile must not be overwritten by a
    // stale spec, a project deleted meanwhile refuses the gesture instead
    // of resurrecting its freshly removed Units, and the probe only ever
    // bind-mounts a path that was just re-validated — its mount would
    // resurrect a directory deleted during the pull (review of PR #63).
    // When the fresh spec needs other images, the gesture releases the lock
    // and pulls again; a spec that keeps moving gives up after a few
    // rounds. `desired: None` follows the state the reference copy records,
    // re-read under the lock each round: the PHP-update reconciliation must
    // not resurrect a pod an overlapping explicit OFF just stopped (review
    // of PR #63).
    let mut ensured_images: Option<Vec<String>> = None;
    let mut probed_images: Option<Vec<String>> = None;
    let mut birth_write: Option<projects::BirthWrite> = None;
    let mut rounds = 0;
    let (pod, _mode_guard) = loop {
        rounds += 1;
        if rounds > 5 {
            // Exhaustion strikes with no lock held, exactly like a pull or
            // probe failure: the same arbitration decides whether a
            // completed transition or a newer gesture owns the outcome —
            // the stale birth flag must not survive a Native switch, nor
            // the error displace a newer gesture's success (review of
            // PR #63).
            return arbitrate_unlocked_failure(
                pool,
                mode_switch_lock,
                project_id,
                &birth_write,
                ServiceError::InvalidInput(format!(
                    "project {project_id} kept changing while its images were being pulled; retry"
                )),
            )
            .await;
        }
        let guard = mode_switch_lock.lock().await;
        // Read under the lock: a switch to Native completed during the
        // pull must not see its stop undone by this gesture's start, and a
        // transition still holding the lock is simply waited out.
        match get_dev_mode(pool).await {
            Ok(DevMode::Container) => {}
            Ok(_) => {
                // A switch to Native completed while the lock was released
                // for the pull or the probe: the gesture is rejected — and
                // the birth intent it already recorded must not survive it,
                // or a copy-less project would later birth ON from a
                // gesture reported as rejected (review of PR #63). Rolled
                // back ONLY while this gesture's write is still the latest
                // revision: a newer gesture — even one that wrote the same
                // boolean — deliberately left its own intent durable, and
                // restoring `previous` over it would erase it (review of
                // PR #63). A failed rollback surfaces instead of returning
                // the rejection with the stale flag in place.
                if let Some(write) = &birth_write {
                    projects::rollback_birth_state(pool, project_id, write).await?;
                }
                return Ok(ProjectSwitch::NotInContainerMode);
            }
            Err(e) => return Err(e.into()),
        }
        let enabled = match desired {
            Some(explicit) => explicit,
            None => {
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
        // An explicit gesture IS the desired-state decision (ADR 0017):
        // made durable in the row's birth flag FIRST, under the lock,
        // before any resolution or remote mutation — a gesture failing
        // anywhere past this point (a birth gesture failing before any
        // copy lands included) leaves the bulk resolution birthing the
        // copy-less project exactly as the user asked, never from a stale
        // creation-time snapshot; a failure here refuses the gesture
        // before anything moved (review of PR #63).
        if desired.is_some() {
            match &birth_write {
                None => {
                    birth_write =
                        Some(projects::record_birth_state(pool, project_id, enabled).await?);
                }
                Some(write) => {
                    // The birth revision IS the gesture revision: this
                    // gesture's write bumped it before releasing the lock,
                    // and finding another revision now means a NEWER
                    // explicit gesture completed in between — even one
                    // that wrote the same boolean. This stale intent must
                    // not undo it (review of PR #63).
                    if projects::birth_state(pool, project_id).await?.1 != write.revision {
                        return Err(ServiceError::GestureSuperseded);
                    }
                }
            }
        }
        // A spec that cannot resolve — a missing tree, an unreadable .env,
        // a PHP version without image — must never pin a running pod ON:
        // off falls back to the deposited identity alone, while on keeps
        // refusing with the resolution's own error (review of PR #63).
        let pod = match projects::resolve_project_pod(
            pool,
            &unit_paths.php_settings_root,
            &unit_paths.reference_dir,
            project_id,
            enabled,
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
                                // the possibly-running remote pod — the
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
                // path would bind-mount — and resurrect — a directory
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

    // A reference copy pinned to another project's identity under this
    // slug is the ghost of a failed orphan cleanup: depositing over it
    // would adopt its still-running workload — the copy then identifies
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
    let deposit_skipped = stale_removal_failed && pod.enabled;
    if deposit_skipped {
        // An ON deposit would land an ENABLED pod definition beside the
        // surviving stale member: skipping the immediate start is not
        // enough — a Machine reboot would follow that definition and start
        // the replacement alongside the survivor on the same port. The
        // prior recorded rendering stays in place instead; the surfaced
        // failure plus the cleared marker below make the next gesture
        // retry the removal and the deposit together (review of PR #63).
        // An OFF deposit stays safe: disabled, nothing starts it at boot.
        log::warn!(
            "[Mode] Pod {} not redeposited: its stale members could not be removed",
            pod.slug
        );
    } else {
        match units::deposit_and_start(podman, &pod.units(), &unit_paths.reference_dir, None).await
        {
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
    let gesture = if deposit_skipped {
        // Nothing was deposited: the prior recorded rendering and the
        // Machine agree, there is nothing to repair and nothing safe to
        // start (review of PR #63).
        Ok(())
    } else if !failed_units.is_empty() && (pod.enabled || !pod_recorded) {
        // Repair path: each unrecorded file is re-pinned to its surviving
        // host copy — switching off with an unrecorded `.pod` then leaves
        // the pod running exactly as its recorded ON state says, switching
        // on starts nothing against a recorded OFF — or removed from the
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
        // copy failed is repaired first, and the stop still runs —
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
                // resolved by this successful stop — and a token that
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
                off_failure.map_or(Ok(()), Err)
            }
            Err(stop_failure) => {
                // The OFF rendering landed but the pod kept running: a
                // relaunch would read it as a manually started stale
                // disabled pod, recycle it onto the OFF rendering and mark
                // it applied — running forever against the recorded state.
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
                    // restored to ON — the local write needs no Machine —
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
                        // remember the missing stop — the durable token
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
        if needing {
            units::restart_services(podman, std::slice::from_ref(&service)).await
        } else {
            units::start_services(podman, std::slice::from_ref(&service)).await
        }
    };
    let gesture_ok = gesture.is_ok();
    match gesture {
        Ok(()) => {
            // Only a pod whose every Unit verifiably landed — and whose
            // stale members are actually gone — may be marked applied;
            // anything else is retried by the next gesture. A failed write
            // SURFACES: reporting Applied would clear the pending error
            // while every later launch keeps restarting the healthy pod
            // against the same silent failure (review of PR #63).
            if fully_deposited
                && !stale_removal_failed
                && let Err(e) =
                    super::database::finish(podman, &unit_paths.reference_dir, &pod).await
            {
                log::warn!(
                    "[Mode] Reconciliation of {} did not complete: {e}",
                    pod.slug
                );
                first_failure.get_or_insert(ServiceError::InitFailed(format!(
                    "the reconciliation of {} did not complete: {e}",
                    pod.slug
                )));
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
        // surfaced error even when the gesture already failed — the caller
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

    // The Caddyfile follows the deposited desired state whatever happened
    // above: a partially failed gesture must not leave the proxy serving the
    // opposite of what the reference copies say.
    if let Err(failure) = steps.apply_project_proxy().await {
        log::warn!("[Mode] Applying the project proxy failed, the gesture continues: {failure}");
        first_failure.get_or_insert(failure);
    }

    first_failure.map_or(Ok(ProjectSwitch::Applied), Err)
}

/// Repairs the Unit files of a pod whose rendering did not verifiably land
/// under the current gesture: each one is re-pinned to its surviving host
/// copy (the recorded state wins), or removed from the Machine when no copy
/// exists — a failed first deposit must not leave an untracked runnable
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

/// Switches off a project whose spec cannot resolve, from the deposited
/// identity alone: the reference copy is redeposited with its `[Install]`
/// section stripped — the section's absence IS the off state (ADR 0017) —
/// then the pod is stopped. Any failure re-pins the remote file to the
/// surviving ON copy and completes without stopping (or after the failed
/// stop): the recorded state, the proxy and the running pod must stay
/// consistent — a stop completed over an unrecorded OFF would leave the
/// proxy routing to a stopped pod and a later startup redepositing ON
/// without a start (review of PR #63). A project never deposited is off
/// already: nothing runs for it, and `Ok(false)` tells the caller nothing
/// was mutated — no startup snapshot needs superseding. The applied marker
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
            // the only memory of the missing stop — a failed write chains,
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
    // this successful degraded stop — left standing, a bulk reconciliation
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

/// The slugs of `disabled_needing` whose pod service is in an active-ish
/// `is-active` state (anything but `inactive` and `failed`: an `activating`
/// one is in flight and gets recycled too). `None` when the observation
/// itself failed — whether any of them runs is then unknowable.
async fn observe_active_disabled(
    podman: &impl PodmanPort,
    disabled_needing: &[&projects::ProjectPod],
) -> Option<std::collections::HashSet<String>> {
    if disabled_needing.is_empty() {
        return Some(std::collections::HashSet::new());
    }
    let pod_units: Vec<_> = disabled_needing.iter().map(|pod| pod.pod_unit()).collect();
    match units::observe_unit_states(podman, &pod_units).await {
        Ok(states) => Some(
            disabled_needing
                .iter()
                .zip(states)
                .filter(|(_, state)| !matches!(state.as_str(), "inactive" | "failed"))
                .map(|(pod, _)| pod.slug.clone())
                .collect(),
        ),
        Err(e) => {
            log::warn!("[Mode] Stale disabled pods not observed: {e}");
            None
        }
    }
}

/// Stops every native service except the Proxy local and Mailpit: both run
/// in either mode. Mailpit is the shared mail history of every project
/// whatever its mode, and the pods reach it on the host gateway (ADR 0025).
pub async fn stop_native_services_except_proxy(native: &NativeStopHandles) {
    cloudflared::stop_all_tunnels_internal(native.tunnels.clone()).await;
    php::stop_all_fpm_internal(native.php_fpm.clone()).await;
    datastore::stop_all_services(native.datastore.clone()).await;
    stop_service(native.reverb.clone(), reverb::SERVICE).await;
    stop_service(native.garage.clone(), garage::SERVICE).await;
    stop_service(native.typesense.clone(), typesense::SERVICE).await;
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use sqlx::sqlite::SqlitePoolOptions;

    use super::*;
    use crate::domain::services::mode::machine::MachineState;
    use crate::infra::podman::Machine;
    use crate::infra::podman::fake::{PodmanCall, ScriptedPodman, command_failed};
    use crate::shared::event_emitter::EventEmit;

    const LINUX_X64: Platform = Platform {
        os: "linux",
        arch: "x86_64",
    };

    /// One step of the switch as recorded by [`RecordingSteps`].
    #[derive(Debug, Clone, PartialEq, Eq)]
    enum Step {
        ImagesReady,
        StopNatives,
        Probe(String),
        ApplyProxy(DevMode),
        StartNatives,
    }

    /// Records the steps the switch drives, and can make the Proxy local
    /// apply or the write probe fail.
    #[derive(Default)]
    struct RecordingSteps {
        steps: Vec<Step>,
        proxy_failure: Option<String>,
        probe_failure: Option<ServiceError>,
    }

    impl ModeSwitchSteps for RecordingSteps {
        async fn stop_native_services(&mut self) {
            self.steps.push(Step::StopNatives);
        }

        async fn images_ready(&mut self) {
            self.steps.push(Step::ImagesReady);
        }

        async fn probe_project_writes(
            &mut self,
            pods: &[&crate::domain::services::mode::projects::ProjectPod],
        ) -> Result<()> {
            // One recorded step per probed pod: the grouped seam keeps the
            // per-pod visibility the sequential loop had.
            for pod in pods {
                self.steps.push(Step::Probe(pod.slug.clone()));
            }
            match self.probe_failure.take() {
                Some(failure) if !pods.is_empty() => Err(failure),
                _ => Ok(()),
            }
        }

        async fn apply_local_proxy(&mut self, mode: DevMode) -> Result<()> {
            self.steps.push(Step::ApplyProxy(mode));
            match self.proxy_failure.take() {
                Some(detail) => Err(ServiceError::ConfigGeneration(detail)),
                None => Ok(()),
            }
        }

        async fn start_native_services(&mut self) {
            self.steps.push(Step::StartNatives);
        }
    }

    /// The default Machine as listed by the fake, running unless said otherwise.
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
    /// script for one file (issue #58), `sh` with the heredocs on stdin.
    fn raw_deposit_call(file: &str, content: &str) -> PodmanCall {
        PodmanCall::Ssh {
            command: vec!["sh".to_string()],
            stdin: Some(
                format!(
                    "set -e\numask 077\nmkdir -p {dir}\ncat > {dir}/'{file}' <<'FADOGEN_UNIT_EOF'\n{content}FADOGEN_UNIT_EOF\n",
                    dir = units::QUADLET_DIR
                )
                .into_bytes(),
            ),
        }
    }

    /// Scripts the three ssh answers a successful no-project switch
    /// consumes: the cold-booted stop, the batched deposit and the
    /// daemon-reload. The static catalog is the network alone — no image to
    /// check, and no standalone container for the deposit to start.
    fn with_unit_rollout_ssh(podman: ScriptedPodman) -> ScriptedPodman {
        podman
            .ssh_output(ok_ssh())
            .ssh_output(ok_ssh())
            .ssh_output(ok_ssh())
    }

    /// Event emitter that records the event names it receives.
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

    /// A migrated SQLite database in a temp dir, with the settings singleton
    /// row the migrations insert.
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

    #[tokio::test]
    async fn switch_to_container_persists_stops_natives_reconciles_deploys_units_then_emits() {
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        let podman = with_unit_rollout_ssh(
            ScriptedPodman::new()
                .version(Some("6.0.2"))
                .machines(running_default_machine()),
        );
        let (emitter, events) = recording_emitter();
        let mut steps = RecordingSteps::default();

        switch_to_container(
            &podman,
            Platform::MACOS_ARM64,
            &unit_paths,
            &pool,
            &emitter,
            &mut steps,
        )
        .await
        .expect("switch succeeds");

        let calls = podman.calls();
        assert_eq!(calls[0], PodmanCall::ClientVersion);
        assert_eq!(calls[1], PodmanCall::ListMachines);
        // A stopped Machine keeps its Quadlets enabled: the reconcile may
        // have cold-booted them against the still-running natives, so they
        // are stopped right away — before the potentially long pre-pull,
        // never alongside the natives for the duration of a download.
        assert_eq!(
            calls[2],
            PodmanCall::ssh(&["systemctl", "--user", "stop", "fadogen-network.service",])
        );
        // The static catalog carries no image any more: the pre-pull has
        // nothing to check, and the deposit follows the stop directly. One
        // batched deposit (the heredoc script on stdin), detailed in the
        // units tests.
        assert!(matches!(&calls[3], PodmanCall::Ssh { stdin: Some(_), .. }));
        assert_eq!(
            calls[4],
            PodmanCall::ssh(&["systemctl", "--user", "daemon-reload"])
        );
        // The deposit starts standalone containers only, and the static
        // catalog has none left: the daemon-reload ends the rollout.
        assert_eq!(calls.len(), 5);
        // The reference copy landed in Fadogen's data directory.
        assert!(unit_paths.reference_dir.join("fadogen.network").is_file());
        assert_eq!(
            steps.steps,
            vec![
                Step::ImagesReady,
                Step::StopNatives,
                Step::ApplyProxy(DevMode::Container),
            ]
        );
        assert_eq!(get_dev_mode(&pool).await.unwrap(), DevMode::Container);
        assert_eq!(
            *events.lock().unwrap(),
            vec![events::MODE_CHANGED.to_string()]
        );
    }

    #[tokio::test]
    async fn switch_to_container_completes_then_surfaces_a_failing_unit() {
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        // The static catalog starts nothing on deposit any more, so the
        // failing Unit is a project pod: the switch drives its start and
        // the Machine refuses it.
        create_project(&pool, "alpha", "8.4").await;
        let podman = ScriptedPodman::new()
            .version(Some("6.0.2"))
            .machines(running_default_machine())
            .ssh_output(ok_ssh()) // stop the cold-booted units
            .ssh_output(ok_ssh()) // image exists php: present
            .ssh_output(ok_ssh()) // batched deposit
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(1),
                stderr: "mount point busy".into(),
                ..Default::default()
            }); // restart fadogen-alpha-pod.service
        let (emitter, events) = recording_emitter();
        let mut steps = RecordingSteps::default();

        let err = switch_to_container(
            &podman,
            Platform::MACOS_ARM64,
            &unit_paths,
            &pool,
            &emitter,
            &mut steps,
        )
        .await
        .expect_err("the completed switch still surfaces the failure");

        // The switch never stays half done: the proxy is applied and the
        // mode change is emitted, then the failure surfaces so the UI can
        // name the broken Unit instead of reporting a clean switch. The
        // images-ready notification fired before the failure: the caller
        // may clear a stale startup pre-pull error even on this `Err`.
        assert!(matches!(
            err,
            ServiceError::UnitFailed { name, .. } if name == "fadogen-alpha-pod.service"
        ));
        assert_eq!(
            steps.steps,
            vec![
                Step::ImagesReady,
                Step::Probe("alpha".into()),
                Step::StopNatives,
                Step::ApplyProxy(DevMode::Container),
            ]
        );
        assert!(
            events
                .lock()
                .unwrap()
                .contains(&events::MODE_CHANGED.to_string())
        );
    }

    #[tokio::test]
    async fn switch_to_container_creates_and_starts_an_absent_machine() {
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        let podman = with_unit_rollout_ssh(
            ScriptedPodman::new()
                .version(Some("6.0.2"))
                .machines(vec![])
                .init_result(Ok(()))
                .start_result(Ok(())),
        );
        let (emitter, events) = recording_emitter();
        let mut steps = RecordingSteps::default();

        switch_to_container(
            &podman,
            Platform::MACOS_ARM64,
            &unit_paths,
            &pool,
            &emitter,
            &mut steps,
        )
        .await
        .expect("switch succeeds");

        assert_eq!(
            podman.calls()[..4],
            vec![
                PodmanCall::ClientVersion,
                PodmanCall::ListMachines,
                PodmanCall::InitDefaultMachine,
                PodmanCall::StartDefaultMachine,
            ]
        );
        assert_eq!(
            steps.steps,
            vec![
                Step::ImagesReady,
                Step::StopNatives,
                Step::ApplyProxy(DevMode::Container),
            ]
        );
        // Three Machine transitions (creating, starting, running), then the
        // mode change itself.
        assert_eq!(
            *events.lock().unwrap(),
            vec![
                events::MACHINE_STATE_CHANGED.to_string(),
                events::MACHINE_STATE_CHANGED.to_string(),
                events::MACHINE_STATE_CHANGED.to_string(),
                events::MODE_CHANGED.to_string(),
            ]
        );
    }

    #[tokio::test]
    async fn switch_to_container_surfaces_a_machine_failure_before_the_proxy() {
        let (_dir, pool) = test_pool().await;
        let podman = ScriptedPodman::new()
            .version(Some("6.0.2"))
            .machines(vec![])
            .init_result(Err(command_failed("machine init", "no disk space")));
        let (_unit_dir, unit_paths) = test_unit_paths();
        let (emitter, events) = recording_emitter();
        let mut steps = RecordingSteps::default();

        let err = switch_to_container(
            &podman,
            Platform::MACOS_ARM64,
            &unit_paths,
            &pool,
            &emitter,
            &mut steps,
        )
        .await
        .expect_err("machine failure surfaces");

        assert!(matches!(err, ServiceError::MachineUnavailable(d) if d.contains("no disk space")));
        // The Machine comes up before any mutation now: its failure leaves
        // the natives running and the mode untouched.
        assert_eq!(steps.steps, vec![]);
        assert!(
            !events
                .lock()
                .unwrap()
                .contains(&events::MODE_CHANGED.to_string())
        );
    }

    #[tokio::test]
    async fn switch_to_container_refuses_without_podman_and_touches_nothing() {
        let (_dir, pool) = test_pool().await;
        let podman = ScriptedPodman::new().version(None);
        let (_unit_dir, unit_paths) = test_unit_paths();
        let (emitter, events) = recording_emitter();
        let mut steps = RecordingSteps::default();

        let err = switch_to_container(
            &podman,
            Platform::MACOS_ARM64,
            &unit_paths,
            &pool,
            &emitter,
            &mut steps,
        )
        .await
        .expect_err("switch refused");

        assert!(matches!(err, ServiceError::PodmanNotInstalled));
        assert!(steps.steps.is_empty());
        assert_eq!(get_dev_mode(&pool).await.unwrap(), DevMode::Native);
        assert!(events.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn switch_to_container_refuses_old_podman_and_unsupported_platform() {
        let (_dir, pool) = test_pool().await;
        let (emitter, _events) = recording_emitter();

        let (_unit_dir, unit_paths) = test_unit_paths();
        let podman = ScriptedPodman::new().version(Some("5.6.0"));
        let mut steps = RecordingSteps::default();
        let err = switch_to_container(
            &podman,
            Platform::MACOS_ARM64,
            &unit_paths,
            &pool,
            &emitter,
            &mut steps,
        )
        .await
        .expect_err("too old");
        assert!(matches!(err, ServiceError::PodmanTooOld { .. }));
        assert!(steps.steps.is_empty());

        let podman = ScriptedPodman::new().version(Some("6.0.2"));
        let mut steps = RecordingSteps::default();
        let err = switch_to_container(&podman, LINUX_X64, &unit_paths, &pool, &emitter, &mut steps)
            .await
            .expect_err("unsupported platform");
        assert!(matches!(
            err,
            ServiceError::ContainerModeUnsupportedPlatform
        ));
        assert!(steps.steps.is_empty());
        assert_eq!(get_dev_mode(&pool).await.unwrap(), DevMode::Native);
    }

    #[tokio::test]
    async fn switch_to_container_surfaces_a_proxy_failure_after_completing() {
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        let podman = with_unit_rollout_ssh(
            ScriptedPodman::new()
                .version(Some("6.0.2"))
                .machines(running_default_machine()),
        );
        let (emitter, events) = recording_emitter();
        let mut steps = RecordingSteps {
            proxy_failure: Some("Caddy reload failed".into()),
            ..Default::default()
        };

        let err = switch_to_container(
            &podman,
            Platform::MACOS_ARM64,
            &unit_paths,
            &pool,
            &emitter,
            &mut steps,
        )
        .await
        .expect_err("proxy failure surfaces");

        assert!(matches!(err, ServiceError::ConfigGeneration(d) if d.contains("reload")));
        assert_eq!(
            steps.steps,
            vec![
                Step::ImagesReady,
                Step::StopNatives,
                Step::ApplyProxy(DevMode::Container),
            ]
        );
        // The mode did change: the event fires so the UI refreshes, and the
        // failure surfaces on top of it.
        assert!(
            events
                .lock()
                .unwrap()
                .contains(&events::MODE_CHANGED.to_string())
        );
    }

    #[tokio::test]
    async fn switch_to_native_aborts_when_the_references_are_unreadable() {
        // Unreadable references mean the deposited pods are unknowable:
        // switching anyway would leave them running against the natives, so
        // nothing is mutated at all.
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, mut unit_paths) = test_unit_paths();
        update_dev_mode(&pool, DevMode::Container).await.unwrap();
        // A file where the reference dir should be: read_dir fails.
        let file = unit_paths.reference_dir.with_extension("file");
        std::fs::write(&file, "").unwrap();
        unit_paths.reference_dir = file;
        let podman = ScriptedPodman::new();
        let (emitter, events) = recording_emitter();
        let mut steps = RecordingSteps::default();

        let err = switch_to_native(&podman, &unit_paths, &pool, &emitter, &mut steps)
            .await
            .expect_err("unreadable references abort the switch");

        assert!(matches!(err, ServiceError::InitFailed(_)));
        assert_eq!(get_current_mode(&pool).await, DevMode::Container);
        assert!(steps.steps.is_empty());
        assert!(podman.calls().is_empty());
        assert!(events.lock().unwrap().is_empty());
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

    #[tokio::test]
    async fn switch_to_container_probes_deposits_and_starts_the_enabled_project_pods() {
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        // `alpha` has no reference copy and no watched directory: born on.
        // `beta` was deposited before with its [Install] section absent: the
        // redeposit preserves that switched-off state (ADR 0017).
        create_project(&pool, "alpha", "8.4").await;
        let beta = create_project(&pool, "beta", "8.4").await;
        std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
        std::fs::write(
            unit_paths.reference_dir.join("fadogen-beta.pod"),
            format!(
                "# FadogenProject={}\n[Pod]\nPodName=fadogen-beta\n",
                projects::volume_key(&beta.id).unwrap()
            ),
        )
        .unwrap();
        let podman = ScriptedPodman::new()
            .version(Some("6.0.2"))
            .machines(running_default_machine())
            .ssh_output(ok_ssh()) // stop the cold-booted units
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(3),
                stdout: "inactive\n".into(),
                ..Default::default()
            }) // is-active fadogen-beta-pod.service: the stale disabled pod is down
            .ssh_output(ok_ssh()) // image exists php (alpha; beta is off): present
            .ssh_output(ok_ssh()) // batched deposit of the six files
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(3),
                stdout: "inactive\n".into(),
                ..Default::default()
            }) // fresh is-active: beta still down, marked without a gesture
            .ssh_output(ok_ssh()); // restart fadogen-alpha-pod.service
        let (emitter, _events) = recording_emitter();
        let mut steps = RecordingSteps::default();

        switch_to_container(
            &podman,
            Platform::MACOS_ARM64,
            &unit_paths,
            &pool,
            &emitter,
            &mut steps,
        )
        .await
        .expect("switch succeeds");

        // The write probe ran for the switched-on pod only (beta stays
        // stopped and writes nothing) before any mode mutation, then the
        // proxy was applied last.
        assert_eq!(
            steps.steps,
            vec![
                Step::ImagesReady,
                Step::Probe("alpha".into()),
                Step::StopNatives,
                Step::ApplyProxy(DevMode::Container),
            ]
        );
        let calls = podman.calls();
        assert_eq!(calls.len(), 9);
        // The cold-booted units are stopped first, then beta — switched off
        // and stale — is checked for a manual start (it stays down).
        assert_eq!(
            calls[3],
            PodmanCall::ssh(&[
                "systemctl",
                "--user",
                "is-active",
                "fadogen-beta-pod.service"
            ])
        );
        // The pre-pull only checks the images the switch is about to run:
        // alpha's PHP image alone — the static catalog carries none, beta
        // is switched off, and its identical image is deduplicated anyway.
        assert!(
            matches!(&calls[4], PodmanCall::Ssh { command, .. } if command[..3] == ["podman", "image", "exists"].map(String::from))
        );
        // ONE batched deposit for the five files — the static network then
        // each project's pod and member (issue #58).
        assert!(matches!(&calls[5], PodmanCall::Ssh { stdin: Some(_), .. }));
        assert_eq!(
            calls[6],
            PodmanCall::ssh(&["systemctl", "--user", "daemon-reload"])
        );
        // A daemon-reload never starts anything: the switch explicitly
        // brings up the pods whose desired state is on — and only those
        // (beta stays down). Alpha has no applied marker yet, so it is
        // restarted rather than started (identical on a stopped pod, and a
        // cold-booted one gets recycled onto the fresh files). The fresh
        // observation of the stale disabled pod comes first.
        assert_eq!(
            calls[7],
            PodmanCall::ssh(&[
                "systemctl",
                "--user",
                "is-active",
                "fadogen-beta-pod.service"
            ])
        );
        assert_eq!(
            calls[8],
            PodmanCall::ssh(&[
                "systemctl",
                "--user",
                "restart",
                "fadogen-alpha-pod.service"
            ])
        );
        // Success marks both pods applied: alpha after its restart, beta
        // because a switched-off pod runs nothing.
        assert!(
            unit_paths
                .reference_dir
                .join("fadogen-alpha.applied")
                .is_file()
        );
        assert!(
            unit_paths
                .reference_dir
                .join("fadogen-beta.applied")
                .is_file()
        );
        // The reference copies carry the desired state for the next switch.
        let alpha = std::fs::read_to_string(unit_paths.reference_dir.join("fadogen-alpha.pod"))
            .expect("alpha reference copy");
        assert!(alpha.contains("[Install]"));
        let beta = std::fs::read_to_string(unit_paths.reference_dir.join("fadogen-beta.pod"))
            .expect("beta reference copy");
        assert!(!beta.contains("[Install]"));
    }

    #[tokio::test]
    async fn switch_to_container_restarts_an_enabled_pod_whose_units_changed() {
        // An enabled pod can be running from a cold boot on the old
        // deposited configuration; `systemctl start` on an active service
        // reloads nothing, so a .env change (engine, port, credentials)
        // would silently keep the old container. A pod whose rendered Units
        // differ from the reference copies is restarted instead — the
        // reconciliation ADR 0015 prescribes.
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        let alpha = create_project(&pool, "alpha", "8.4").await;
        claim_port(&pool, &alpha.id, 20777).await;
        std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
        // Deposited before with an [Install] section (enabled) and a
        // rendering that no longer matches the current resolution.
        std::fs::write(
            unit_paths.reference_dir.join("fadogen-alpha.pod"),
            format!(
                "# FadogenProject={}\n[Pod]\nPodName=fadogen-alpha\nPublishPort=127.0.0.1:20776:8080\n\n[Install]\nWantedBy=default.target\n",
                projects::volume_key(&alpha.id).unwrap()
            ),
        )
        .unwrap();
        let podman = ScriptedPodman::new()
            .version(Some("6.0.2"))
            .machines(running_default_machine())
            .ssh_output(ok_ssh()) // stop the cold-booted units
            .ssh_output(ok_ssh()) // image exists php: present
            .ssh_output(ok_ssh()) // batched deposit of the four files
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()); // restart fadogen-alpha-pod.service
        let (emitter, _events) = recording_emitter();
        let mut steps = RecordingSteps::default();

        switch_to_container(
            &podman,
            Platform::MACOS_ARM64,
            &unit_paths,
            &pool,
            &emitter,
            &mut steps,
        )
        .await
        .expect("switch succeeds");

        let calls = podman.calls();
        assert_eq!(calls.len(), 7);
        assert_eq!(
            calls[6],
            PodmanCall::ssh(&[
                "systemctl",
                "--user",
                "restart",
                "fadogen-alpha-pod.service"
            ])
        );
    }

    #[tokio::test]
    async fn a_fadogen_update_prepulls_the_new_tags_and_restarts_the_running_pods() {
        // A Fadogen release bumps the pinned tags in the compiled catalog: the
        // applied marker still records the previous release's rendering, so
        // the pod needs reconciliation. The switch pre-pulls the missing new
        // tags with progress BEFORE the natives stop — instead of letting
        // the restart pull them implicitly, in silence — then rewrites the
        // Units and restarts the pod onto the new images (ADR 0015).
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        let alpha = create_project(&pool, "alpha", "8.4").await;
        claim_port(&pool, &alpha.id, 20777).await;
        std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
        // Deposited enabled by the previous release.
        std::fs::write(
            unit_paths.reference_dir.join("fadogen-alpha.pod"),
            format!(
                "# FadogenProject={}\n[Pod]\nPodName=fadogen-alpha\nPublishPort=127.0.0.1:20777:8080\n\n[Install]\nWantedBy=default.target\n",
                projects::volume_key(&alpha.id).unwrap()
            ),
        )
        .unwrap();
        // The applied marker records the previous release's rendering,
        // where the PHP Unit referenced an older pinned tag.
        std::fs::write(
            unit_paths.reference_dir.join("fadogen-alpha.applied"),
            "# fadogen-alpha.pod\n[Pod]\n# fadogen-alpha-php.container\nImage=docker.io/serversideup/php:8.4.20-frankenphp\n",
        )
        .unwrap();
        let podman = ScriptedPodman::new()
            .version(Some("6.0.2"))
            .machines(running_default_machine())
            .ssh_output(ok_ssh()) // stop the cold-booted units
            .ssh_output(absent_ssh()) // image exists php: the new tag is missing
            .ssh_output(ok_ssh()) // pull the new php tag
            .ssh_output(ok_ssh()) // batched deposit of the four files
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()); // restart fadogen-alpha-pod.service
        let (emitter, events) = recording_emitter();
        let mut steps = RecordingSteps::default();

        switch_to_container(
            &podman,
            Platform::MACOS_ARM64,
            &unit_paths,
            &pool,
            &emitter,
            &mut steps,
        )
        .await
        .expect("switch succeeds");

        let calls = podman.calls();
        assert_eq!(calls.len(), 8);
        // The pre-pull runs right after the cold-booted stop, before the
        // probe: everything still runs natively while the images download.
        assert_eq!(
            calls[3],
            PodmanCall::ssh(&[
                "podman",
                "image",
                "exists",
                "docker.io/serversideup/php:8.4.23-frankenphp-v4.5.1",
            ])
        );
        assert_eq!(
            calls[4],
            PodmanCall::ssh(&[
                "podman",
                "pull",
                "docker.io/serversideup/php:8.4.23-frankenphp-v4.5.1",
            ])
        );
        // The stale marker triggers the reconciliation restart, never a
        // plain start.
        assert_eq!(
            calls[7],
            PodmanCall::ssh(&[
                "systemctl",
                "--user",
                "restart",
                "fadogen-alpha-pod.service"
            ])
        );
        // The progress reached the UI and the batch was closed.
        let emitted = events.lock().unwrap();
        assert!(emitted.contains(&events::MODE_IMAGE_PULL_PROGRESS.to_string()));
        assert!(emitted.contains(&events::MODE_IMAGE_PULL_COMPLETE.to_string()));
        // The marker now records the current release's rendering: the next
        // switch has nothing to reconcile.
        let marker =
            std::fs::read_to_string(unit_paths.reference_dir.join("fadogen-alpha.applied"))
                .unwrap();
        assert!(marker.contains("Image=docker.io/serversideup/php:8.4.23-frankenphp-v4.5.1"));
    }

    #[tokio::test]
    async fn a_disabled_pod_started_during_the_prepull_defers_its_gesture() {
        // The first observation feeds the pre-pull batch AND the probe set:
        // a stale disabled pod seen inactive there can be started manually
        // while the potentially long pre-pull runs. Trusting the first
        // snapshot would mark the running pod applied without any gesture
        // (review of PR #62) — but recycling it now would run a workload
        // that was never probed through the shared mount: the fresh
        // observation still sees it, the gesture is DEFERRED and the marker
        // stays behind, so the next switch — observing it active up front —
        // pulls, probes and restarts it (review of PR #63).
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        let beta = create_project(&pool, "beta", "8.4").await;
        claim_port(&pool, &beta.id, 20777).await;
        std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
        std::fs::write(
            unit_paths.reference_dir.join("fadogen-beta.pod"),
            format!(
                "# FadogenProject={}\n[Pod]\nPodName=fadogen-beta\n",
                projects::volume_key(&beta.id).unwrap()
            ),
        )
        .unwrap();
        let podman = ScriptedPodman::new()
            .version(Some("6.0.2"))
            .machines(running_default_machine())
            .ssh_output(ok_ssh()) // stop the cold-booted units
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(3),
                stdout: "inactive\n".into(),
                ..Default::default()
            }) // first is-active: down, its images stay out of the first batch
            .ssh_output(ok_ssh()) // batched deposit of the four files
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(0),
                stdout: "active\n".into(),
                ..Default::default()
            }); // fresh is-active: started manually during the pre-pull
        let (emitter, _events) = recording_emitter();
        let mut steps = RecordingSteps::default();

        switch_to_container(
            &podman,
            Platform::MACOS_ARM64,
            &unit_paths,
            &pool,
            &emitter,
            &mut steps,
        )
        .await
        .expect_err("the deferred gesture is a pending reconciliation");

        let calls = podman.calls();
        // The fresh observation is the LAST call: the pod was never in the
        // probe set, so no try-restart follows — the gesture is deferred to
        // the next switch, which will observe it active up front.
        // No fresh-image pull either: a pod started DURING the pull is
        // deferred, and pulling for a workload nothing starts could refuse
        // the whole switch on an unavailable registry (review of PR #63).
        assert_eq!(calls.len(), 7);
        assert_eq!(
            calls[6],
            PodmanCall::ssh(&[
                "systemctl",
                "--user",
                "is-active",
                "fadogen-beta-pod.service"
            ])
        );
        // No marker: the deferred pod must stay in the reconciliation's
        // sight, never read as applied.
        assert!(
            !unit_paths
                .reference_dir
                .join("fadogen-beta.applied")
                .exists()
        );
    }

    #[tokio::test]
    async fn a_manually_started_disabled_pod_is_restarted_by_the_switch() {
        // A switched-off pod normally runs nothing — but a manual
        // `systemctl start` inside the Machine may have brought one up, and
        // its rendering went stale since (a release bump, a .env edit).
        // Marking it applied without a gesture would strand it on the old
        // configuration for good: the switch observes the stale disabled
        // pods, pre-pulls the images of the active ones and restarts them
        // like an enabled pod (review of PR #62).
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        let beta = create_project(&pool, "beta", "8.4").await;
        claim_port(&pool, &beta.id, 20777).await;
        std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
        // Deposited switched off; no applied marker: needing reconciliation.
        std::fs::write(
            unit_paths.reference_dir.join("fadogen-beta.pod"),
            format!(
                "# FadogenProject={}\n[Pod]\nPodName=fadogen-beta\n",
                projects::volume_key(&beta.id).unwrap()
            ),
        )
        .unwrap();
        let podman = ScriptedPodman::new()
            .version(Some("6.0.2"))
            .machines(running_default_machine())
            .ssh_output(ok_ssh()) // stop the cold-booted units
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(0),
                stdout: "active\n".into(),
                ..Default::default()
            }) // first is-active: manually started, images join the batch
            .ssh_output(absent_ssh()) // image exists php: missing
            .ssh_output(ok_ssh()) // pull php — the restart must not pull implicitly
            .ssh_output(ok_ssh()) // batched deposit of the four files
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(0),
                stdout: "active\n".into(),
                ..Default::default()
            }) // fresh is-active: still running, the gesture proceeds
            .ssh_output(ok_ssh()); // try-restart fadogen-beta-pod.service
        let (emitter, _events) = recording_emitter();
        let mut steps = RecordingSteps::default();

        switch_to_container(
            &podman,
            Platform::MACOS_ARM64,
            &unit_paths,
            &pool,
            &emitter,
            &mut steps,
        )
        .await
        .expect("switch succeeds");

        // The active stale disabled pod IS about to run: its try-restart
        // recycles it onto the freshly resolved image, so it passes the
        // real shared-mount write check like any workload the switch
        // starts (review of PR #63).
        assert_eq!(
            steps.steps,
            vec![
                Step::ImagesReady,
                Step::Probe("beta".into()),
                Step::StopNatives,
                Step::ApplyProxy(DevMode::Container),
            ]
        );
        let calls = podman.calls();
        assert_eq!(calls.len(), 10);
        assert_eq!(
            calls[3],
            PodmanCall::ssh(&[
                "systemctl",
                "--user",
                "is-active",
                "fadogen-beta-pod.service"
            ])
        );
        assert_eq!(
            calls[5],
            PodmanCall::ssh(&[
                "podman",
                "pull",
                "docker.io/serversideup/php:8.4.23-frankenphp-v4.5.1",
            ])
        );
        // The gesture is decided on a fresh observation after the deposit,
        // and it is try-restart, never restart: a pod that stopped in the
        // meantime must not be revived against its desired state — systemd
        // itself checks activity at the moment of the gesture.
        assert_eq!(
            calls[8],
            PodmanCall::ssh(&[
                "systemctl",
                "--user",
                "is-active",
                "fadogen-beta-pod.service"
            ])
        );
        assert_eq!(
            calls[9],
            PodmanCall::ssh(&[
                "systemctl",
                "--user",
                "try-restart",
                "fadogen-beta-pod.service",
            ])
        );
        assert!(
            unit_paths
                .reference_dir
                .join("fadogen-beta.applied")
                .is_file()
        );
        // The desired state stays off: only the running instance was
        // recycled onto the fresh configuration.
        let reference =
            std::fs::read_to_string(unit_paths.reference_dir.join("fadogen-beta.pod")).unwrap();
        assert!(!reference.contains("[Install]"));
    }

    #[tokio::test]
    async fn an_unobservable_first_snapshot_prepulls_the_disabled_pods_images() {
        // The first observation failed transiently, but the decisive one
        // after the deposit can recover and report the stale disabled pod
        // active: its try-restart must not fall back on the implicit pull.
        // An unobservable first snapshot therefore includes every stale
        // disabled pod's images in the batch, conservatively (review of
        // PR #62).
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        let beta = create_project(&pool, "beta", "8.4").await;
        claim_port(&pool, &beta.id, 20777).await;
        std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
        std::fs::write(
            unit_paths.reference_dir.join("fadogen-beta.pod"),
            format!(
                "# FadogenProject={}\n[Pod]\nPodName=fadogen-beta\n",
                projects::volume_key(&beta.id).unwrap()
            ),
        )
        .unwrap();
        let podman = ScriptedPodman::new()
            .version(Some("6.0.2"))
            .machines(running_default_machine())
            .ssh_output(ok_ssh()) // stop the cold-booted units
            .ssh_result(Err(command_failed("machine ssh", "broken pipe"))) // first is-active fails
            .ssh_output(absent_ssh()) // image exists php: missing, pulled conservatively
            .ssh_output(ok_ssh()) // pull php
            .ssh_output(ok_ssh()) // batched deposit of the four files
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(0),
                stdout: "active\n".into(),
                ..Default::default()
            }) // fresh is-active recovers: the pod runs
            .ssh_output(ok_ssh()); // try-restart fadogen-beta-pod.service
        let (emitter, _events) = recording_emitter();
        let mut steps = RecordingSteps::default();

        switch_to_container(
            &podman,
            Platform::MACOS_ARM64,
            &unit_paths,
            &pool,
            &emitter,
            &mut steps,
        )
        .await
        .expect("switch succeeds");

        let calls = podman.calls();
        assert_eq!(calls.len(), 10);
        assert_eq!(
            calls[5],
            PodmanCall::ssh(&[
                "podman",
                "pull",
                "docker.io/serversideup/php:8.4.23-frankenphp-v4.5.1",
            ])
        );
        assert_eq!(
            calls[9],
            PodmanCall::ssh(&[
                "systemctl",
                "--user",
                "try-restart",
                "fadogen-beta-pod.service",
            ])
        );
        assert!(
            unit_paths
                .reference_dir
                .join("fadogen-beta.applied")
                .is_file()
        );
    }

    #[tokio::test]
    async fn an_unobservable_stale_disabled_pod_keeps_its_marker_pending() {
        // The observation of the stale disabled pods failed: whether one of
        // them still runs is unknowable, and marking it applied could
        // strand a running instance on its old configuration. The marker
        // stays behind, so the next gesture retries the reconciliation.
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        let beta = create_project(&pool, "beta", "8.4").await;
        claim_port(&pool, &beta.id, 20777).await;
        std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
        std::fs::write(
            unit_paths.reference_dir.join("fadogen-beta.pod"),
            format!(
                "# FadogenProject={}\n[Pod]\nPodName=fadogen-beta\n",
                projects::volume_key(&beta.id).unwrap()
            ),
        )
        .unwrap();
        let podman = ScriptedPodman::new()
            .version(Some("6.0.2"))
            .machines(running_default_machine())
            .ssh_output(ok_ssh()) // stop the cold-booted units
            .ssh_result(Err(command_failed("machine ssh", "broken pipe"))) // first is-active fails
            .ssh_output(ok_ssh()) // image exists php: pulled conservatively, present
            .ssh_output(ok_ssh()) // batched deposit of the four files
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_result(Err(command_failed("machine ssh", "broken pipe"))); // fresh is-active fails too
        let (emitter, _events) = recording_emitter();
        let mut steps = RecordingSteps::default();

        switch_to_container(
            &podman,
            Platform::MACOS_ARM64,
            &unit_paths,
            &pool,
            &emitter,
            &mut steps,
        )
        .await
        .expect_err("the unobservable pod is a pending reconciliation");

        let calls = podman.calls();
        assert_eq!(calls.len(), 8);
        // No gesture on the pod: both observations failed, the marker waits.
        // The fresh observation is the last call the switch makes.
        assert_eq!(
            calls[7],
            PodmanCall::ssh(&[
                "systemctl",
                "--user",
                "is-active",
                "fadogen-beta-pod.service"
            ])
        );
        assert!(
            !unit_paths
                .reference_dir
                .join("fadogen-beta.applied")
                .exists()
        );
    }

    #[tokio::test]
    async fn an_unreadable_source_mode_refuses_the_switch_before_any_mutation() {
        // The source mode gates the refusal cleanups: unreadable means
        // unknowable, and either guess is wrong somewhere — assuming
        // Container would skip the cleanup of a real transition's cold
        // boot, assuming Native would stop a live retry's deployment. The
        // switch is refused up front instead, nothing mutated.
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        let podman = ScriptedPodman::new().version(Some("6.0.2"));
        let (emitter, events) = recording_emitter();
        let mut steps = RecordingSteps::default();
        pool.close().await;

        let err = switch_to_container(
            &podman,
            Platform::MACOS_ARM64,
            &unit_paths,
            &pool,
            &emitter,
            &mut steps,
        )
        .await
        .expect_err("unreadable source mode refuses the switch");

        assert!(matches!(err, ServiceError::Infra(_)));
        assert_eq!(steps.steps, vec![]);
        assert_eq!(podman.calls(), vec![PodmanCall::ClientVersion]);
        assert!(events.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_failed_retry_in_container_mode_keeps_the_deployment_running() {
        // Already in Container mode (a startup pre-pull failed, the user
        // retries): the refusal cleanup exists for units a Machine cold
        // boot may have started DURING a Native-to-Container switch — here
        // the running units are the legitimate deployment the startup
        // failure path deliberately preserved, and stopping them would
        // take the whole environment down (review of PR #62).
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        update_dev_mode(&pool, DevMode::Container).await.unwrap();
        create_project(&pool, "alpha", "8.4").await;
        let podman = ScriptedPodman::new()
            .version(Some("6.0.2"))
            .machines(running_default_machine())
            .ssh_output(absent_ssh()) // image exists php: missing
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(125),
                stderr: "pinging container registry: connection refused".into(),
                ..Default::default()
            }); // pull php fails — and NO stop follows
        let (emitter, _events) = recording_emitter();
        let mut steps = RecordingSteps::default();

        let err = switch_to_container(
            &podman,
            Platform::MACOS_ARM64,
            &unit_paths,
            &pool,
            &emitter,
            &mut steps,
        )
        .await
        .expect_err("failed pull refuses the retry");

        assert!(matches!(err, ServiceError::ImagePullFailed { .. }));
        assert_eq!(steps.steps, vec![]);
        // No systemctl stop was issued: the active deployment survives.
        assert_eq!(podman.calls().len(), 4);
        assert_eq!(get_dev_mode(&pool).await.unwrap(), DevMode::Container);
    }

    #[tokio::test]
    async fn switch_to_container_refuses_when_the_cold_boot_stop_fails() {
        // The Machine reconcile may have cold-booted previously enabled
        // Units against the still-running natives: if their stop fails,
        // continuing into the potentially long pull would leave both
        // stacks fighting over ports the whole time — and a later refusal
        // would leave the unstopped containers running alongside the
        // natives for good (review of PR #63). The switch refuses right
        // there, nothing mutated.
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        let podman = ScriptedPodman::new()
            .version(Some("6.0.2"))
            .machines(running_default_machine())
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(1),
                stderr: "job canceled".into(),
                ..Default::default()
            }); // stop the cold-booted units fails
        let (emitter, events) = recording_emitter();
        let mut steps = RecordingSteps::default();

        let err = switch_to_container(
            &podman,
            Platform::MACOS_ARM64,
            &unit_paths,
            &pool,
            &emitter,
            &mut steps,
        )
        .await
        .expect_err("the failed cold-boot stop refuses the switch");

        assert!(matches!(err, ServiceError::UnitFailed { .. }));
        assert_eq!(podman.calls().len(), 3);
        assert!(steps.steps.is_empty());
        assert_eq!(get_dev_mode(&pool).await.unwrap(), DevMode::Native);
        assert!(
            !events
                .lock()
                .unwrap()
                .contains(&events::MODE_CHANGED.to_string())
        );
    }

    #[tokio::test]
    async fn switch_to_container_refuses_when_a_pull_fails() {
        // A registry unreachable mid-switch must refuse the switch while
        // everything still runs natively: no probe ran, the mode never left
        // Native, and the cold-booted Units are stopped best-effort.
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        create_project(&pool, "alpha", "8.4").await;
        let podman = ScriptedPodman::new()
            .version(Some("6.0.2"))
            .machines(running_default_machine())
            .ssh_output(ok_ssh()) // stop the cold-booted units, up front
            .ssh_output(absent_ssh()) // image exists php: missing
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(125),
                stderr: "pinging container registry: connection refused".into(),
                ..Default::default()
            }); // pull php fails — and the refusal stops nothing more
        let (emitter, events) = recording_emitter();
        let mut steps = RecordingSteps::default();

        let err = switch_to_container(
            &podman,
            Platform::MACOS_ARM64,
            &unit_paths,
            &pool,
            &emitter,
            &mut steps,
        )
        .await
        .expect_err("failed pull refuses the switch");

        assert!(matches!(
            err,
            ServiceError::ImagePullFailed { reference, .. }
                if reference == "docker.io/serversideup/php:8.4.23-frankenphp-v4.5.1"
        ));
        assert_eq!(steps.steps, vec![]);
        assert_eq!(get_dev_mode(&pool).await.unwrap(), DevMode::Native);
        // The cold-booted units were stopped right after the reconcile —
        // nothing ran alongside the natives during the pull — and the
        // refusal has nothing left to stop.
        let calls = podman.calls();
        assert_eq!(calls.len(), 5);
        assert_eq!(
            calls[2],
            PodmanCall::ssh(&[
                "systemctl",
                "--user",
                "stop",
                "fadogen-alpha-php.service",
                "fadogen-alpha-pod.service",
                "fadogen-network.service",
            ])
        );
        assert!(
            !events
                .lock()
                .unwrap()
                .contains(&events::MODE_CHANGED.to_string())
        );
    }

    #[tokio::test]
    async fn a_partially_deposited_pod_is_not_marked_applied() {
        // The restart of a pod whose Unit deposit failed may still succeed
        // on the surviving old definition: recording the desired rendering
        // as applied would make the next successful rollout skip the
        // required restart. The marker only advances when every Unit of
        // the pod actually landed.
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        create_project(&pool, "alpha", "8.4").await;
        let podman = ScriptedPodman::new()
            .version(Some("6.0.2"))
            .machines(running_default_machine())
            .ssh_output(ok_ssh()) // stop the cold-booted units
            .ssh_output(ok_ssh()) // image exists php: present
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(1),
                stderr: "disk full".into(),
                ..Default::default()
            }) // the batched deposit fails: every file of the batch pending
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()) // rollback: stop the uninventoried pod
            .ssh_output(ok_ssh()) // rollback: rm its remote files
            .ssh_output(ok_ssh()); // rollback: daemon-reload
        let (emitter, _events) = recording_emitter();
        let mut steps = RecordingSteps::default();

        let err = switch_to_container(
            &podman,
            Platform::MACOS_ARM64,
            &unit_paths,
            &pool,
            &emitter,
            &mut steps,
        )
        .await
        .expect_err("the failed deposit surfaces");

        assert!(matches!(
            err,
            ServiceError::UnitFailed { name, .. } if name.contains("fadogen-alpha.pod")
        ));
        assert!(
            !unit_paths
                .reference_dir
                .join("fadogen-alpha.applied")
                .exists()
        );
        // The surviving member deposit was rolled back with the pod: no
        // untracked remote file outlives the failed first deposit.
        assert_eq!(
            podman.calls().last(),
            Some(&PodmanCall::ssh(&["systemctl", "--user", "daemon-reload"]))
        );
    }

    #[tokio::test]
    async fn an_unwritable_inventory_refuses_the_deposit_before_any_remote_write() {
        // The reference copies are the Native switch's stop list AND the
        // orphan sweep's map: a deposit whose host inventory cannot record
        // anything — not even the in-flight token — must not write a
        // single remote file, or an untracked runnable Quadlet would
        // survive invisible to both (review of PR #63, tightened by the
        // Codex review of PR #66). The switch never starts the pod, and
        // the defensive rollback still clears the Machine side.
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        create_project(&pool, "alpha", "8.4").await;
        std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
        // A read-only reference dir: nothing host-side can be recorded.
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(
            &unit_paths.reference_dir,
            std::fs::Permissions::from_mode(0o555),
        )
        .unwrap();
        let podman = ScriptedPodman::new()
            .version(Some("6.0.2"))
            .machines(running_default_machine())
            .ssh_output(ok_ssh()) // stop the cold-booted units
            .ssh_output(ok_ssh()) // image exists php: present
            .ssh_output(ok_ssh()) // rollback: stop the pod's services
            .ssh_output(ok_ssh()) // rollback: rm the remote files
            .ssh_output(ok_ssh()); // rollback: daemon-reload
        let (emitter, _events) = recording_emitter();
        let mut steps = RecordingSteps::default();

        let err = switch_to_container(
            &podman,
            Platform::MACOS_ARM64,
            &unit_paths,
            &pool,
            &emitter,
            &mut steps,
        )
        .await
        .expect_err("the unwritable inventory surfaces");
        std::fs::set_permissions(
            &unit_paths.reference_dir,
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();

        assert!(matches!(
            err,
            ServiceError::InitFailed(detail) if detail.contains("deposit token")
        ));
        // No deposit, no start: the refused batch wrote nothing remotely,
        // and the defensive rollback is the only Machine mutation.
        let calls = podman.calls();
        assert_eq!(calls.len(), 7);
        assert_eq!(
            calls[4],
            PodmanCall::ssh(&[
                "systemctl",
                "--user",
                "stop",
                "fadogen-alpha-php.service",
                "fadogen-alpha-pod.service",
            ])
        );
        assert_eq!(
            calls[5],
            PodmanCall::ssh(&[
                "rm",
                "-f",
                &format!("{}/'fadogen-alpha.pod'", units::QUADLET_DIR),
                &format!("{}/'fadogen-alpha-php.container'", units::QUADLET_DIR),
            ])
        );
        assert_eq!(
            calls[6],
            PodmanCall::ssh(&["systemctl", "--user", "daemon-reload"])
        );
        assert!(
            !unit_paths
                .reference_dir
                .join("fadogen-alpha.applied")
                .exists()
        );
    }

    #[tokio::test]
    async fn switch_to_native_removes_the_retired_mailpit_unit_too() {
        // The Container reconciliation is not the only path that meets a
        // surviving mailpit.container: a launch whose pre-pull failed
        // leaves the Machine running it, and the native Mailpit this switch
        // starts back would find 1025 and 8025 taken. The transition takes
        // it away before the natives come up.
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        update_dev_mode(&pool, DevMode::Container).await.unwrap();
        std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
        std::fs::write(
            unit_paths.reference_dir.join("mailpit.container"),
            "[Container]\n",
        )
        .unwrap();
        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // stop mailpit.service
            .ssh_output(ok_ssh()) // rm the retired file
            .ssh_output(ok_ssh()) // daemon-reload after the removal
            .ssh_output(ok_ssh()); // stop of the delivered Units
        let (emitter, _events) = recording_emitter();
        let mut steps = RecordingSteps::default();

        switch_to_native(&podman, &unit_paths, &pool, &emitter, &mut steps)
            .await
            .expect("switch succeeds");

        assert_eq!(
            podman.calls(),
            vec![
                PodmanCall::ssh(&["systemctl", "--user", "stop", "mailpit.service"]),
                PodmanCall::ssh(&[
                    "rm",
                    "-f",
                    &format!("{}/'mailpit.container'", units::QUADLET_DIR)
                ]),
                PodmanCall::ssh(&["systemctl", "--user", "daemon-reload"]),
                PodmanCall::ssh(&["systemctl", "--user", "stop", "fadogen-network.service"]),
            ]
        );
        assert!(!unit_paths.reference_dir.join("mailpit.container").exists());
        assert_eq!(
            steps.steps,
            vec![Step::ApplyProxy(DevMode::Native), Step::StartNatives,]
        );
    }

    #[tokio::test]
    async fn switch_to_container_removes_the_retired_mailpit_unit() {
        // A Machine that ran a past release still holds mailpit.container,
        // whose container republishes 1025 and 8025 against the native
        // Mailpit that now serves both modes (ADR 0025). Nothing delivers
        // it any more, so the switch is what takes it away — stop, rm,
        // daemon-reload (ADR 0013).
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
        std::fs::write(
            unit_paths.reference_dir.join("mailpit.container"),
            "[Container]\nImage=docker.io/axllent/mailpit:v1.27.11\n",
        )
        .unwrap();
        let podman = ScriptedPodman::new()
            .version(Some("6.0.2"))
            .machines(running_default_machine())
            .ssh_output(ok_ssh()) // stop the cold-booted units
            .ssh_output(ok_ssh()) // stop mailpit.service
            .ssh_output(ok_ssh()) // rm the retired file
            .ssh_output(ok_ssh()) // daemon-reload after the removal
            .ssh_output(ok_ssh()) // batched deposit
            .ssh_output(ok_ssh()); // daemon-reload
        let (emitter, _events) = recording_emitter();
        let mut steps = RecordingSteps::default();

        switch_to_container(
            &podman,
            Platform::MACOS_ARM64,
            &unit_paths,
            &pool,
            &emitter,
            &mut steps,
        )
        .await
        .expect("switch succeeds");

        let calls = podman.calls();
        assert_eq!(calls.len(), 8);
        assert_eq!(
            calls[3],
            PodmanCall::ssh(&["systemctl", "--user", "stop", "mailpit.service"])
        );
        assert_eq!(
            calls[4],
            PodmanCall::ssh(&[
                "rm",
                "-f",
                &format!("{}/'mailpit.container'", units::QUADLET_DIR)
            ])
        );
        assert_eq!(
            calls[5],
            PodmanCall::ssh(&["systemctl", "--user", "daemon-reload"])
        );
        // The reference copy goes with it: the next switch has nothing left
        // to remove and drives no gesture at all.
        assert!(!unit_paths.reference_dir.join("mailpit.container").exists());
    }

    #[tokio::test]
    async fn switch_to_container_removes_the_stale_member_units() {
        // A past .env asked for MariaDB; the project no longer does: the
        // deposited member files must be stopped and removed before the pod
        // starts, or the stale database would restart with it (review of
        // PR #59). Stop before rm before daemon-reload, members before
        // volumes.
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        let alpha = create_project(&pool, "alpha", "8.4").await;
        let key = projects::volume_key(&alpha.id).expect("usable project id");
        let volume_file = format!("fadogen-alpha-{key}-mariadb-data.volume");
        std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
        // The stale family's identity-bearing pod copy, switched on: a
        // family without it reads as an identity-less residue and is swept
        // instead of the stale-member flow (review of PR #63).
        std::fs::write(
            unit_paths.reference_dir.join("fadogen-alpha.pod"),
            format!(
                "# FadogenProject={key}\n[Pod]\nPodName=fadogen-alpha\n\n[Install]\nWantedBy=default.target\n"
            ),
        )
        .unwrap();
        std::fs::write(unit_paths.reference_dir.join(&volume_file), "[Volume]\n").unwrap();
        std::fs::write(
            unit_paths.reference_dir.join("fadogen-alpha-db.container"),
            "[Container]\n",
        )
        .unwrap();
        let podman = ScriptedPodman::new()
            .version(Some("6.0.2"))
            .machines(running_default_machine())
            .ssh_output(ok_ssh()) // stop the cold-booted units
            .ssh_output(ok_ssh()) // image exists php: present
            .ssh_output(ok_ssh()) // stop the stale members
            .ssh_output(ok_ssh()) // rm their deposited files
            .ssh_output(ok_ssh()) // daemon-reload after the removal
            .ssh_output(ok_ssh()) // batched deposit of the four files
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()); // restart fadogen-alpha-pod.service
        let (emitter, _events) = recording_emitter();
        let mut steps = RecordingSteps::default();

        switch_to_container(
            &podman,
            Platform::MACOS_ARM64,
            &unit_paths,
            &pool,
            &emitter,
            &mut steps,
        )
        .await
        .expect("switch succeeds");

        let calls = podman.calls();
        assert_eq!(calls.len(), 10);
        assert_eq!(
            calls[4],
            PodmanCall::ssh(&[
                "systemctl",
                "--user",
                "stop",
                "fadogen-alpha-db.service",
                &format!("fadogen-alpha-{key}-mariadb-data-volume.service"),
            ])
        );
        assert_eq!(
            calls[5],
            PodmanCall::ssh(&[
                "rm",
                "-f",
                &format!("{}/'{volume_file}'", units::QUADLET_DIR),
                &format!("{}/'fadogen-alpha-db.container'", units::QUADLET_DIR),
            ])
        );
        assert_eq!(
            calls[6],
            PodmanCall::ssh(&["systemctl", "--user", "daemon-reload"])
        );
        // The stale reference copies are gone and nothing redeposited them.
        assert!(!unit_paths.reference_dir.join(&volume_file).exists());
        assert!(
            !unit_paths
                .reference_dir
                .join("fadogen-alpha-db.container")
                .exists()
        );
    }

    #[tokio::test]
    async fn switch_to_container_removes_the_orphan_project_units() {
        // A project deleted while its Units were deposited (the app closed,
        // or the removal failed) leaves a pod that would keep running and
        // come back at every Machine boot: the switch removes the orphan
        // files — stop, rm, daemon-reload — and the applied marker, before
        // the redeposit (review of PR #59).
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        let alpha = create_project(&pool, "alpha", "8.4").await;
        claim_port(&pool, &alpha.id, 20777).await;
        std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
        std::fs::write(
            unit_paths.reference_dir.join("fadogen-ghost.pod"),
            "[Pod]\n",
        )
        .unwrap();
        std::fs::write(
            unit_paths.reference_dir.join("fadogen-ghost-php.container"),
            "[Container]\n",
        )
        .unwrap();
        std::fs::write(unit_paths.reference_dir.join("fadogen-ghost.applied"), "#").unwrap();
        let podman = ScriptedPodman::new()
            .version(Some("6.0.2"))
            .machines(running_default_machine())
            .ssh_output(ok_ssh()) // stop the cold-booted units (ghost included)
            .ssh_output(ok_ssh()) // image exists php: present
            .ssh_output(ok_ssh()) // stop the orphan units
            .ssh_output(ok_ssh()) // rm the orphan files
            .ssh_output(ok_ssh()) // daemon-reload after the orphan removal
            .ssh_output(ok_ssh()) // batched deposit of the four files
            .ssh_output(ok_ssh()) // daemon-reload
            .ssh_output(ok_ssh()); // restart fadogen-alpha-pod.service
        let (emitter, _events) = recording_emitter();
        let mut steps = RecordingSteps::default();

        switch_to_container(
            &podman,
            Platform::MACOS_ARM64,
            &unit_paths,
            &pool,
            &emitter,
            &mut steps,
        )
        .await
        .expect("switch succeeds");

        let calls = podman.calls();
        assert_eq!(calls.len(), 10);
        assert_eq!(
            calls[4],
            PodmanCall::ssh(&[
                "systemctl",
                "--user",
                "stop",
                "fadogen-ghost-php.service",
                "fadogen-ghost-pod.service",
            ])
        );
        assert_eq!(
            calls[5],
            PodmanCall::ssh(&[
                "rm",
                "-f",
                &format!("{}/'fadogen-ghost.pod'", units::QUADLET_DIR),
                &format!("{}/'fadogen-ghost-php.container'", units::QUADLET_DIR),
            ])
        );
        assert_eq!(
            calls[6],
            PodmanCall::ssh(&["systemctl", "--user", "daemon-reload"])
        );
        for name in [
            "fadogen-ghost.pod",
            "fadogen-ghost-php.container",
            "fadogen-ghost.applied",
        ] {
            assert!(
                !unit_paths.reference_dir.join(name).exists(),
                "{name} must be gone"
            );
        }
        // The living project was redeposited untouched.
        assert!(unit_paths.reference_dir.join("fadogen-alpha.pod").is_file());
    }

    #[tokio::test]
    async fn switch_to_container_refuses_when_the_write_probe_fails() {
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        create_project(&pool, "alpha", "8.4").await;
        // A reference-only pod (its project is gone) boots too on a cold
        // start: the refusal must stop it as well.
        std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
        std::fs::write(
            unit_paths.reference_dir.join("fadogen-ghost.pod"),
            "[Pod]\n",
        )
        .unwrap();
        // Version, machine list, the up-front stop of the cold-booted
        // Units (the reference-only ghost pod included), then the two image
        // presence checks: the probe refusal deposits nothing and has
        // nothing left to stop.
        let podman = ScriptedPodman::new()
            .version(Some("6.0.2"))
            .machines(running_default_machine())
            .ssh_output(ok_ssh()) // stop the cold-booted units, up front
            .ssh_output(ok_ssh()); // image exists php: present
        let (emitter, events) = recording_emitter();
        let mut steps = RecordingSteps {
            probe_failure: Some(ServiceError::WriteProbeFailed {
                path: "/Users/dev/projects/alpha".into(),
                detail: "permission denied".into(),
            }),
            ..Default::default()
        };

        let err = switch_to_container(
            &podman,
            Platform::MACOS_ARM64,
            &unit_paths,
            &pool,
            &emitter,
            &mut steps,
        )
        .await
        .expect_err("probe failure refuses the switch");

        assert!(matches!(err, ServiceError::WriteProbeFailed { .. }));
        // The probe runs before any mode mutation: the natives (tunnels
        // included) were never stopped and the mode never left Native.
        // The pre-pull succeeded before the probe refused the switch: the
        // notification fired, only then did the probe fail.
        assert_eq!(
            steps.steps,
            vec![Step::ImagesReady, Step::Probe("alpha".into())]
        );
        let calls = podman.calls();
        assert_eq!(calls.len(), 4);
        assert_eq!(calls[0], PodmanCall::ClientVersion);
        assert_eq!(calls[1], PodmanCall::ListMachines);
        // The cold-booted stop came right after the reconcile — the ghost
        // reference-only pod included — and nothing ran alongside the
        // natives during the pre-pull; the refusal stops nothing more.
        assert_eq!(
            calls[2],
            PodmanCall::ssh(&[
                "systemctl",
                "--user",
                "stop",
                "fadogen-ghost-pod.service",
                "fadogen-alpha-php.service",
                "fadogen-alpha-pod.service",
                "fadogen-network.service",
            ])
        );
        assert_eq!(get_current_mode(&pool).await, DevMode::Native);
        assert!(events.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn switch_to_container_refuses_a_php_version_without_frankenphp_image() {
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        create_project(&pool, "legacy", "8.2").await;
        let podman = ScriptedPodman::new()
            .version(Some("6.0.2"))
            .machines(running_default_machine());
        let (emitter, events) = recording_emitter();
        let mut steps = RecordingSteps::default();

        let err = switch_to_container(
            &podman,
            Platform::MACOS_ARM64,
            &unit_paths,
            &pool,
            &emitter,
            &mut steps,
        )
        .await
        .expect_err("missing image refuses the switch");

        assert!(matches!(
            err,
            ServiceError::NoFrankenphpImage { name, version }
                if name == "legacy" && version == "8.2"
        ));
        // Refused before any probe or deposit.
        // Resolution runs before any mutation: the natives were never
        // stopped and the mode never left Native.
        assert_eq!(steps.steps, vec![]);
        // The Machine was never touched either: only the Engine probe ran.
        assert_eq!(podman.calls(), vec![PodmanCall::ClientVersion]);
        assert!(events.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn switch_to_native_stops_the_deposited_project_pods_without_disabling_them() {
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        update_dev_mode(&pool, DevMode::Container).await.unwrap();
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
        let podman = ScriptedPodman::new().ssh_output(ok_ssh());
        let (emitter, _events) = recording_emitter();
        let mut steps = RecordingSteps::default();

        switch_to_native(&podman, &unit_paths, &pool, &emitter, &mut steps)
            .await
            .expect("switch succeeds");

        // One stop in reverse dependency order, project pods included, and
        // nothing else: no redeposit, no rm — the deposited files keep their
        // [Install] sections, so coming back finds the exact state (ADR 0017).
        assert_eq!(
            podman.calls(),
            vec![PodmanCall::ssh(&[
                "systemctl",
                "--user",
                "stop",
                "fadogen-alpha-pod.service",
                "fadogen-network.service",
            ])]
        );
        let reference =
            std::fs::read_to_string(unit_paths.reference_dir.join("fadogen-alpha.pod")).unwrap();
        assert_eq!(reference, deposited);
    }

    #[tokio::test]
    async fn switch_to_native_persists_stops_units_applies_proxy_starts_natives_then_emits() {
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        update_dev_mode(&pool, DevMode::Container).await.unwrap();
        let podman = ScriptedPodman::new().ssh_output(ok_ssh());
        let (emitter, events) = recording_emitter();
        let mut steps = RecordingSteps::default();

        switch_to_native(&podman, &unit_paths, &pool, &emitter, &mut steps)
            .await
            .expect("switch succeeds");

        assert_eq!(
            podman.calls(),
            vec![PodmanCall::ssh(&[
                "systemctl",
                "--user",
                "stop",
                "fadogen-network.service",
            ])]
        );
        assert_eq!(
            steps.steps,
            vec![Step::ApplyProxy(DevMode::Native), Step::StartNatives]
        );
        assert_eq!(get_dev_mode(&pool).await.unwrap(), DevMode::Native);
        assert_eq!(
            *events.lock().unwrap(),
            vec![events::MODE_CHANGED.to_string()]
        );
    }

    #[tokio::test]
    async fn switch_to_native_succeeds_even_when_the_machine_is_unreachable() {
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        update_dev_mode(&pool, DevMode::Container).await.unwrap();
        let podman =
            ScriptedPodman::new().ssh_result(Err(command_failed("machine ssh", "not running")));
        let (emitter, events) = recording_emitter();
        let mut steps = RecordingSteps::default();

        switch_to_native(&podman, &unit_paths, &pool, &emitter, &mut steps)
            .await
            .expect("an unreachable Machine holds no ports, the switch proceeds");

        assert_eq!(
            steps.steps,
            vec![Step::ApplyProxy(DevMode::Native), Step::StartNatives]
        );
        assert_eq!(get_dev_mode(&pool).await.unwrap(), DevMode::Native);
        assert_eq!(events.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn round_trip_leaves_the_native_mode_persisted_and_never_stops_the_machine() {
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        let podman = with_unit_rollout_ssh(
            ScriptedPodman::new()
                .version(Some("6.0.2"))
                .machines(running_default_machine()),
        )
        .ssh_output(ok_ssh()); // stop of the Units on the way back
        let (emitter, events) = recording_emitter();
        let mut steps = RecordingSteps::default();

        switch_to_container(
            &podman,
            Platform::MACOS_ARM64,
            &unit_paths,
            &pool,
            &emitter,
            &mut steps,
        )
        .await
        .unwrap();
        switch_to_native(&podman, &unit_paths, &pool, &emitter, &mut steps)
            .await
            .unwrap();

        assert_eq!(
            steps.steps,
            vec![
                Step::ImagesReady,
                Step::StopNatives,
                Step::ApplyProxy(DevMode::Container),
                Step::ApplyProxy(DevMode::Native),
                Step::StartNatives,
            ]
        );
        assert_eq!(get_dev_mode(&pool).await.unwrap(), DevMode::Native);
        assert_eq!(events.lock().unwrap().len(), 2);
        // Going back to Native only stopped the Units over ssh: no Machine
        // mutation of any kind (the boundary has no stop operation at all).
        let calls = podman.calls();
        assert_eq!(calls.len(), 6);
        assert!(
            calls[2..]
                .iter()
                .all(|c| matches!(c, PodmanCall::Ssh { .. }))
        );
        assert_eq!(
            calls.last(),
            Some(&PodmanCall::ssh(&[
                "systemctl",
                "--user",
                "stop",
                "fadogen-network.service",
            ]))
        );
    }

    /// One step of a project switch as recorded by [`RecordingProjectSteps`].
    #[derive(Debug, Clone, PartialEq, Eq)]
    enum PStep {
        Probe(String),
        ApplyProxy,
    }

    /// Records the steps a project switch drives, and can make the write
    /// probe fail.
    #[derive(Default)]
    struct RecordingProjectSteps {
        steps: Vec<PStep>,
        probe_failure: Option<ServiceError>,
    }

    impl ProjectSwitchSteps for RecordingProjectSteps {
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
            Ok(())
        }
    }

    #[tokio::test]
    async fn switch_project_on_deposits_with_install_reloads_then_starts() {
        // Switching a project on IS the enablement gesture of ADR 0017:
        // redeposit the pod file WITH its [Install] section, daemon-reload,
        // then explicitly start the pod's service — the reload never starts
        // anything. The reference copy then carries the desired state for
        // every later redeposit, and the Caddyfile follows it.
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        update_dev_mode(&pool, DevMode::Container).await.unwrap();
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
            },
            &alpha.id,
            Some(true),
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
                "docker.io/serversideup/php:8.4.23-frankenphp-v4.5.1",
            ])
        );
        assert!(matches!(&calls[1], PodmanCall::Ssh { stdin: Some(_), .. }));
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
        // superseded any in-flight startup snapshot — a pending startup
        // rollout must not redeposit its older desired state over this
        // gesture (review of PR #63) — then the proxy followed the new
        // desired state.
        assert_eq!(
            steps.steps,
            vec![PStep::Probe("alpha".into()), PStep::ApplyProxy]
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

    #[tokio::test]
    async fn switch_project_on_sweeps_a_ghost_copy_before_depositing() {
        // A reference copy left under this slug by a failed orphan cleanup
        // carries ANOTHER identity: depositing over it would adopt the
        // ghost's still-running workload — the copy would then identify
        // THIS project and the sweeps would stop classifying the pod as a
        // ghost. The serialized orphan sweep runs first, and only then does
        // the gesture deposit its own rendering (review of PR #63).
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        update_dev_mode(&pool, DevMode::Container).await.unwrap();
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
            },
            &alpha.id,
            Some(true),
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

    #[tokio::test]
    async fn switch_project_off_redeposits_without_install_reloads_then_stops() {
        // Switching off: redeposit WITHOUT the [Install] section,
        // daemon-reload, stop. The generator drops its wants link at the
        // reload, so the Machine's next boot leaves the pod down.
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        update_dev_mode(&pool, DevMode::Container).await.unwrap();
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
            },
            &alpha.id,
            Some(false),
            &mut steps,
        )
        .await
        .expect("the gesture succeeds");

        let calls = podman.calls();
        assert_eq!(calls.len(), 3);
        // Switching off runs nothing: no image check, no write probe.
        assert_eq!(steps.steps, vec![PStep::ApplyProxy]);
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

    #[tokio::test]
    async fn switch_project_off_works_from_the_deposited_copy_when_the_tree_is_gone() {
        // A switched-on project whose directory was removed cannot be
        // resolved (.env, probe) — but leaving it impossible to switch off
        // would keep its pod running and coming back at every Machine boot
        // until the project is deleted (review of PR #63). Off operates
        // from the deposited identity alone: the reference copy is
        // redeposited with its [Install] section stripped, reloaded, and
        // the pod stopped.
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        update_dev_mode(&pool, DevMode::Container).await.unwrap();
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
            },
            &ghosted.id,
            Some(false),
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
        assert_eq!(steps.steps, vec![PStep::ApplyProxy]);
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

    #[tokio::test]
    async fn switch_project_removes_the_stale_member_units_before_the_redeposit() {
        // The .env dropped its database between gestures: the deposited
        // member files must be stopped and removed before the pod starts
        // again, exactly like the mode switch and the startup rollout do —
        // or the dropped database would come back with the pod (review of
        // PR #63).
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        update_dev_mode(&pool, DevMode::Container).await.unwrap();
        let alpha = create_project(&pool, "stalemember", "8.4").await;
        claim_port(&pool, &alpha.id, 20777).await;
        let key = projects::volume_key(&alpha.id).expect("usable project id");
        let volume_file = format!("fadogen-stalemember-{key}-mariadb-data.volume");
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
            },
            &alpha.id,
            Some(true),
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
                &format!("fadogen-stalemember-{key}-mariadb-data-volume.service"),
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

    #[tokio::test]
    async fn switch_project_off_falls_back_when_the_spec_cannot_resolve() {
        // The tree is not the only way a spec refuses to resolve: an
        // unreadable .env (or a PHP version without image) must not pin a
        // running pod on either — off falls back to the deposited identity
        // on ANY resolution failure (review of PR #63).
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        update_dev_mode(&pool, DevMode::Container).await.unwrap();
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
            },
            &envless.id,
            Some(false),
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

    #[tokio::test]
    async fn a_degraded_off_without_a_copy_blind_removes_the_identity() {
        // No reference copy is NOT proof that nothing was deposited: a
        // first ON deposit can have landed remote Quadlets and lost the
        // Machine before any copy. The degraded OFF runs the
        // identity-derived blind removal — tolerant stop, rm of every
        // catalog shape, daemon-reload — so the remote ON pod cannot keep
        // running or return at Machine boot (review of PR #63). Only the
        // proxy is re-reconciled afterwards.
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        update_dev_mode(&pool, DevMode::Container).await.unwrap();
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
            },
            &ghost.id,
            Some(false),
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
        assert_eq!(steps.steps, vec![PStep::ApplyProxy]);
    }

    #[tokio::test]
    async fn a_degraded_off_repins_on_and_never_stops_when_the_redeposit_fails() {
        // The degraded OFF's redeposit failed: whether the remote kept the
        // ON rendering or took OFF without the copy advancing, stopping
        // would leave the recorded ON state routing the proxy to a stopped
        // pod, and a later startup would redeposit ON without a start. The
        // remote file is re-pinned to the surviving ON copy and nothing is
        // stopped: state stays ON everywhere, the failure surfaces (review
        // of PR #63).
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        update_dev_mode(&pool, DevMode::Container).await.unwrap();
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
            },
            &ghost.id,
            Some(false),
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

    #[tokio::test]
    async fn switch_project_on_still_refuses_a_missing_tree() {
        // On needs the tree: the .env derivation and the write probe both
        // read it, and a pod bind-mounting a dead path would recreate the
        // directory through the mount.
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        update_dev_mode(&pool, DevMode::Container).await.unwrap();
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
            },
            &treeless.id,
            Some(true),
            &mut steps,
        )
        .await
        .expect_err("a missing tree refuses switching on");

        assert!(matches!(err, ServiceError::InvalidInput(_)));
        assert!(podman.calls().is_empty());
        assert!(steps.steps.is_empty());
    }

    #[tokio::test]
    async fn switch_project_refuses_outside_the_container_mode() {
        // The toggle is a Container-mode gesture: in Native mode nothing is
        // deposited, no port is allocated behind the user's back, and the
        // Machine is never touched. The refusal is data, not an error —
        // read under the lock, so a caller like the creation flow stays
        // atomic across an in-flight transition and decides what the
        // refusal means (review of PR #63).
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        let alpha = create_project(&pool, "alpha", "8.4").await;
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
            },
            &alpha.id,
            Some(true),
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

    #[tokio::test]
    async fn switch_project_on_refuses_when_the_pull_fails_and_mutates_nothing() {
        // The pre-pull runs before any mutation (ADR 0015): a registry
        // unreachable refuses the gesture, nothing is deposited and the
        // desired state stays what it was.
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        update_dev_mode(&pool, DevMode::Container).await.unwrap();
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
            },
            &alpha.id,
            Some(true),
            &mut steps,
        )
        .await
        .expect_err("a failed pull refuses the gesture");

        assert!(matches!(err, ServiceError::ImagePullFailed { .. }));
        assert!(steps.steps.is_empty());
        assert_eq!(podman.calls().len(), 2);
        assert!(!unit_paths.reference_dir.join("fadogen-alpha.pod").exists());
    }

    #[tokio::test]
    async fn switch_project_on_refuses_when_the_write_probe_fails() {
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        update_dev_mode(&pool, DevMode::Container).await.unwrap();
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
            },
            &alpha.id,
            Some(true),
            &mut steps,
        )
        .await
        .expect_err("a failed probe refuses the gesture");

        assert!(matches!(err, ServiceError::WriteProbeFailed { .. }));
        // The probe ran, then nothing mutated: no deposit, no proxy.
        assert_eq!(steps.steps, vec![PStep::Probe("alpha".into())]);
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

    #[tokio::test]
    async fn switch_project_redeposits_the_fresh_spec_resolved_under_the_lock() {
        // The unlocked pull can take minutes: a PHP version or .env change
        // landing meanwhile must not be overwritten by the stale spec
        // resolved before the pull. The resolution is redone under the
        // lock, and when it needs other images the gesture releases the
        // lock and pulls again (review of PR #63).
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        update_dev_mode(&pool, DevMode::Container).await.unwrap();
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
            },
            &alpha.id,
            Some(true),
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
                "docker.io/serversideup/php:8.4.23-frankenphp-v4.5.1",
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
                "docker.io/serversideup/php:8.3.32-frankenphp-v4.5.1",
            ])
        );
        // What landed is the fresh spec, not the stale one.
        let member =
            std::fs::read_to_string(unit_paths.reference_dir.join("fadogen-alpha-php.container"))
                .unwrap();
        assert!(member.contains("php:8.3.32-frankenphp-v4.5.1"));
    }

    #[tokio::test]
    async fn switch_project_refuses_when_the_project_vanished_during_the_pull() {
        // The project can be deleted while the unlocked pull runs: the
        // re-resolution under the lock surfaces it, and nothing is
        // deposited — the deletion cleanup must not be undone by a stale
        // spec (review of PR #63).
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        update_dev_mode(&pool, DevMode::Container).await.unwrap();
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
            },
            &alpha.id,
            Some(true),
            &mut steps,
        )
        .await
        .expect_err("the vanished project refuses the gesture");

        assert!(matches!(err, ServiceError::InvalidInput(_)));
        assert_eq!(podman.calls().len(), 1);
        assert!(!unit_paths.reference_dir.join("fadogen-alpha.pod").exists());
    }

    #[tokio::test]
    async fn switch_project_on_never_starts_a_pod_whose_copy_write_failed() {
        // Enabling a deposited switched-off pod: the remote write succeeds
        // but the atomic host-copy write fails, so the surviving copy still
        // says OFF while the remote Quadlet says ON. Starting it would make
        // the UI and the Caddy proxy disagree with the running pod, and
        // systemd would bring it back at the next Machine boot against the
        // recorded desired state (review of PR #63). The gesture must not
        // start the pod — and re-pins the remote file to the surviving
        // copy, so the state stays OFF everywhere.
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        update_dev_mode(&pool, DevMode::Container).await.unwrap();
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
            },
            &alpha.id,
            Some(true),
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

    #[tokio::test]
    async fn switch_project_on_starts_instead_of_restarting_when_already_applied() {
        // The applied marker records the exact configuration the pod last
        // ran (or was stopped) with: when it is current, a restart would
        // needlessly recycle a healthy pod — `start`, a no-op on an active
        // service, is the right gesture (same rule as the mode switch).
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        update_dev_mode(&pool, DevMode::Container).await.unwrap();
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
            },
            &alpha.id,
            Some(true),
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
            },
            &alpha.id,
            Some(true),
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

    #[tokio::test]
    async fn switch_project_off_repins_the_surviving_copy_and_never_stops_on_a_failed_deposit() {
        // The pod file's OFF rendering did not verifiably land: the
        // surviving copy still says ON. Stopping anyway would leave the
        // proxy routing to a stopped pod while the recorded state — read by
        // the UI and by the next switch — says ON (review of PR #63): the
        // gesture stops nothing, re-pins the remote file to the surviving
        // ON copy so every side stays consistent, and the failure surfaces
        // for the user to retry.
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        update_dev_mode(&pool, DevMode::Container).await.unwrap();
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
            },
            &alpha.id,
            Some(false),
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
        assert_eq!(steps.steps, vec![PStep::ApplyProxy]);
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

    #[tokio::test]
    async fn switch_project_off_still_stops_when_only_a_member_copy_fails() {
        // The `.pod` OFF rendering IS recorded — only a member's host copy
        // failed. Suppressing the stop would leave the pod running with OFF
        // recorded, and the next startup's try-restart would keep it alive
        // and mark it applied: the failed member is repaired first, then
        // the stop still runs (review of PR #63).
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        update_dev_mode(&pool, DevMode::Container).await.unwrap();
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
            .ssh_output(ok_ssh()); // stop fadogen-offmember-pod.service — still runs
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
            },
            &alpha.id,
            Some(false),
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

    #[tokio::test]
    async fn switch_project_on_skips_the_start_when_stale_removal_fails() {
        // The .env moved its database to another engine and removing the
        // stale member failed: starting the pod would bring the old member
        // back up alongside the new one on the same port (review of
        // PR #63). The deposit still lands, no service gesture runs, the
        // stale marker is cleared so the next launch retries, and the
        // failure surfaces.
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        update_dev_mode(&pool, DevMode::Container).await.unwrap();
        let alpha = create_project(&pool, "stalefail", "8.4").await;
        claim_port(&pool, &alpha.id, 20777).await;
        std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
        // A stale member deposited by a past .env — its identity-bearing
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
            }); // stop of the stale member fails: removal aborts — NO deposit, NO start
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
            },
            &alpha.id,
            Some(true),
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

    #[tokio::test]
    async fn a_failed_stop_reverts_the_desired_state_to_on() {
        // The OFF rendering landed but the running pod refused to stop:
        // leaving OFF recorded, a relaunch would read the still-active pod
        // as a manually started stale disabled one, recycle it onto the OFF
        // rendering and mark it applied — running forever against the
        // recorded state (review of PR #63). The desired state is reverted
        // to ON instead: the running pod, the copy and the UI agree again,
        // and the surfaced failure invites a retry.
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        update_dev_mode(&pool, DevMode::Container).await.unwrap();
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
            },
            &alpha.id,
            Some(false),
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

    #[tokio::test]
    async fn switch_project_on_removes_a_member_whose_first_copy_never_landed() {
        // The member's remote file landed while its very first host copy
        // write failed: an untracked runnable `.container` that
        // stale-member removal and the orphan sweep — both host-copy driven
        // — could never see again (review of PR #63). The gesture starts
        // nothing and removes the unrecorded member from the Machine; the
        // next gesture redeposits it whole.
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        update_dev_mode(&pool, DevMode::Container).await.unwrap();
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
            },
            &alpha.id,
            Some(true),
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

    #[tokio::test]
    async fn a_failed_enable_gesture_invalidates_the_stale_marker() {
        // The pod was OFF with a current marker; enabling it makes that
        // marker stale, and a start that fails would leave it behind — the
        // next launch would then see an enabled inactive pod WITH a marker,
        // skip the retry reserved for marker-less pods, and re-mark it
        // applied while it stays down for good (review of PR #63). A failed
        // enable clears the marker so the launch retry can tell this from a
        // pod stopped by hand.
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        update_dev_mode(&pool, DevMode::Container).await.unwrap();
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
            },
            &alpha.id,
            Some(true),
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

    #[tokio::test]
    async fn mode_status_reports_the_machine_state_when_the_engine_is_available() {
        let (_dir, pool) = test_pool().await;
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

        assert_eq!(status.machine, Some(MachineState::Stopped));
        // Native mode, Machine not running: the Units are not probed at all.
        assert_eq!(status.units, None);
        assert_eq!(
            podman.calls(),
            vec![PodmanCall::ClientVersion, PodmanCall::ListMachines]
        );
    }

    #[tokio::test]
    async fn mode_status_reports_the_units_in_container_mode_on_a_running_machine() {
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        update_dev_mode(&pool, DevMode::Container).await.unwrap();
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
            }])
        );
    }

    #[tokio::test]
    async fn mode_status_observes_the_deposited_project_pods_too() {
        // A failed project pod must be visible on the dashboard: the
        // observation covers the static catalog AND the deposited pods,
        // derived from the host reference copies — no database resolution,
        // so a deleted project's still-deposited pod shows too. Member
        // files are not observed: the pod's service drives them.
        let (_dir, pool) = test_pool().await;
        let (_unit_dir, unit_paths) = test_unit_paths();
        update_dev_mode(&pool, DevMode::Container).await.unwrap();
        std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
        std::fs::write(
            unit_paths.reference_dir.join("fadogen-alpha.pod"),
            "[Pod]\n",
        )
        .unwrap();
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
                stdout: "active\nfailed\n".into(),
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
            ])
        );
        assert_eq!(
            status.units,
            Some(vec![
                units::UnitStatus {
                    name: "fadogen-network.service".into(),
                    active: true,
                    desired_active: true,
                },
                // The deposited pod carries no [Install]: expected off, and
                // the dashboard must not paint it as failed.
                units::UnitStatus {
                    name: "fadogen-alpha-pod.service".into(),
                    active: false,
                    desired_active: false,
                },
            ])
        );
    }

    #[test]
    fn observable_units_extend_the_catalog_with_the_deposited_pods() {
        // The same list feeds the dashboard observation and the log
        // allowlist: a project pod's journal is readable exactly when its
        // pod is deposited.
        let (_unit_dir, unit_paths) = test_unit_paths();
        std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
        std::fs::write(
            unit_paths.reference_dir.join("fadogen-alpha.pod"),
            "[Pod]\n",
        )
        .unwrap();

        let units = observable_units(&unit_paths).unwrap();

        let names: Vec<String> = units
            .iter()
            .map(|observable| observable.unit.service_name())
            .collect();
        assert_eq!(
            names,
            ["fadogen-network.service", "fadogen-alpha-pod.service",]
        );
    }

    #[tokio::test]
    async fn mode_status_skips_the_machine_when_the_engine_is_unavailable() {
        let (_dir, pool) = test_pool().await;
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

    #[tokio::test]
    async fn mode_status_degrades_a_failed_machine_observation_to_unknown() {
        let (_dir, pool) = test_pool().await;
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
