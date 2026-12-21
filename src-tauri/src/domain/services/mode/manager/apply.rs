use super::*;

pub(super) async fn commit(
    handles: &ModeHandles<'_, impl PodmanPort>,
    project_id: &str,
    target: ProjectTarget,
    steps: &mut impl ProjectSwitchSteps,
    pod: &projects::ProjectPod,
) -> Result<ProjectSwitch> {
    let &ModeHandles {
        podman,
        unit_paths,
        pool,
        ..
    } = handles;
    let entering_container =
        transition::enter_container(handles, project_id, target, steps, pod).await?;
    // A reference copy pinned to another project's identity under this
    // slug is the ghost of a failed orphan cleanup: depositing over it
    // would adopt its still-running workload, the copy then identifies
    // THIS project, the sweeps stop classifying the pod as a ghost, and a
    // failed restart leaves the old workload serving under the new
    // project's name. The serialized orphan sweep runs first (the lock is
    // held), and the gesture refuses instead of depositing when the ghost
    // cannot be removed (review of PR #63).

    let volume_key = projects::required_key(project_id)?;
    if projects::foreign_identity_copy(&unit_paths.reference_dir, &pod.slug, &volume_key)?
        || projects::has_differing_tombstone(&unit_paths.reference_dir, &pod.slug, &volume_key)
    {
        projects::remove_orphan_project_units(podman, pool, &unit_paths.reference_dir).await?;
        steps.orphan_sweep_completed().await;
    }

    // Whether the pod may run on an outdated configuration, known up front:
    // the marker only advances below.
    let needing = !projects::pods_needing_reconciliation(
        std::slice::from_ref(pod),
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
    let stale = projects::stale_member_units(std::slice::from_ref(pod), &unit_paths.reference_dir);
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
        && let Err(failure) = super::super::garage_member::write_config(podman, pod).await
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
    let failed_units = pod.unverified_units(deposit_failed_files.as_ref());
    let fully_deposited = failed_units.is_empty();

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
        super::super::deposit::repair_unrecorded_units(podman, unit_paths, &failed_units).await
    } else if !pod.enabled {
        let stopped = stop::recorded(handles, pod, &failed_units).await;
        pod_switched_off = stopped.is_ok();
        stopped
    } else {
        // Source changes do not change the deposited units. An explicit
        // start must run the compiler again even when the pod is active.
        let rebuild = pod.server.is_compiled() && target == ProjectTarget::Container(true);
        start(handles, pod, steps, needing || rebuild).await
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
                reconcile::members(handles, pod, entering_container, &mut first_failure).await;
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

    let native =
        (target == ProjectTarget::Native && pod_switched_off).then_some(transition::NativeReturn {
            slug: &pod.slug,
            octane: pod.octane,
        });
    transition::finish(handles, project_id, steps, native, first_failure).await
}

async fn start(
    handles: &ModeHandles<'_, impl PodmanPort>,
    pod: &projects::ProjectPod,
    steps: &mut impl ProjectSwitchSteps,
    needing: bool,
) -> Result<()> {
    let podman = handles.podman;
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

    started?;
    match steps.verify_serving(podman, pod).await {
        Err(failure) if !needing => {
            log::warn!(
                "[Mode] Pod {} runs without serving ({failure}): restarting it",
                pod.slug
            );

            units::restart_services(podman, std::slice::from_ref(&service)).await?;
            steps.verify_serving(podman, pod).await
        }
        verified => verified,
    }
}
