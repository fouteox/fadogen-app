use super::*;

pub(super) async fn apply<'a>(
    state: &AppState,
    unit_paths: &UnitPaths,
    resolved: &'a [ProjectPod],
    remote_listing: Option<&HashSet<String>>,
    every_project_free: bool,
    rollout_failure: &mut Option<ServiceError>,
) -> Deposit<'a> {
    // What a past release deposited and this one no longer
    // delivers goes first (see
    // `mode::units::remove_retired_units`): Mailpit's
    // container republishes the ports of the native binary
    // that now serves both modes.
    match mode::units::remove_retired_units(&state.podman, &unit_paths.reference_dir).await {
        // Its container held 1025 and 8025 until now, and
        // the native Mailpit, started far above, before
        // the Engine gate, so it cannot wait for this, was
        // refused them. The ports are free: the start is
        // driven again, a no-op when it already succeeded.
        Ok(true) => {
            start_mailpit_service(
                state.emitter.clone(),
                state.mailpit.running.clone(),
                state.mailpit.startup_error.clone(),
                state.mailpit.logs.clone(),
            )
            .await;
        }
        Ok(false) => {}
        Err(e) => {
            error!("[Startup] Retired Units not removed: {e}");
            rollout_failure.get_or_insert(e);
        }
    }
    // A project deleted while the app was closed (or whose
    // removal failed) left its Units deposited: the orphan
    // files are removed before the redeposit, or the pod
    // would keep running, hold its published port and come
    // back at every Machine boot (review of PR #59).
    let mut ghost_blocked: HashSet<String> = HashSet::new();
    if let Err(e) = mode::projects::remove_orphan_project_units(
        &state.podman,
        &state.db,
        &unit_paths.reference_dir,
    )
    .await
    {
        error!("[Startup] Orphan project Units not removed: {e}");
        rollout_failure.get_or_insert(e);
        // A living slug still held by a deleted project's
        // ghost must neither be redeposited nor driven,
        // exactly like the full switch decides: overwriting
        // the identity would adopt the possibly running
        // ghost workload for good. The guard fails closed,
        // uncomputable, every resolved slug is blocked
        // (review of PR #63).
        ghost_blocked =
            match mode::projects::ghost_held_living_slugs(&state.db, &unit_paths.reference_dir)
                .await
            {
                Ok(blocked) => blocked,
                Err(e) => {
                    error!("[Startup] Ghost-held slugs not computed, every pod blocked: {e}");
                    resolved.iter().map(|pod| pod.slug.clone()).collect()
                }
            };
    }
    // A member the .env no longer asks for is removed
    // before the redeposit, so it cannot restart with its
    // pod. A failed removal leaves the stale service
    // deposited, the deposit and the marker may still
    // advance, so only this accumulator tells the user the
    // cleanup is pending a retry.
    let stale = mode::projects::stale_member_units(resolved, &unit_paths.reference_dir);
    // The pods whose stale members could not be removed: a
    // service gesture would bring the old member back up
    // alongside its replacement on the same port, so those
    // pods get no gesture and no marker this launch
    // (review of PR #63).
    let mut stale_blocked: HashSet<String> = HashSet::new();
    if !stale.is_empty()
        && let Err(e) =
            mode::units::remove_units(&state.podman, &stale, &unit_paths.reference_dir).await
    {
        error!("[Startup] Stale member Units not removed: {e}");
        rollout_failure.get_or_insert(e);
        stale_blocked = resolved
            .iter()
            .filter(|pod| {
                !mode::projects::stale_member_units(
                    std::slice::from_ref(pod),
                    &unit_paths.reference_dir,
                )
                .is_empty()
            })
            .map(|pod| pod.slug.clone())
            .collect();
    }
    // A Garage member reads its configuration in a volume,
    // and a Machine recreated since the last gesture has
    // lost it while the reference copies still name the
    // member: the file is written before this deposit too
    // (ADR 0025). A pod whose file could not be written is
    // held back exactly like one whose stale members
    // survive, its member would restart in a loop. The
    // pre-pull above made the image of the throwaway
    // container present.
    for (slug, failure) in mode::garage_member::write_configs(&state.podman, resolved).await {
        error!("[Startup] Garage configuration of {slug} not written: {failure}");
        rollout_failure.get_or_insert(failure);
        stale_blocked.insert(slug);
    }
    // An enabled pod whose stale members survive is not
    // redeposited either: its fresh [Install] definition
    // beside the survivor would be started by a Machine
    // reboot on the same port, skipping only the service
    // gesture is not enough (review of PR #63). A disabled
    // deposit stays safe: nothing starts it at boot.

    let mut units = mode::units::delivered_units();
    units.extend(
        resolved
            .iter()
            .filter(|pod| {
                eligibility::can_deposit(
                    pod.enabled,
                    ghost_blocked.contains(&pod.slug),
                    stale_blocked.contains(&pod.slug),
                )
            })
            .flat_map(ProjectPod::units),
    );
    // The file names whose rollout failed: a pod owning any
    // of them must not be marked applied below. A broken
    // boundary means nothing verifiably landed at all.
    let mut failed_files: Option<HashSet<String>> = None;
    match mode::units::deposit_and_start(
        &state.podman,
        &units,
        &unit_paths.reference_dir,
        remote_listing,
    )
    .await
    {
        Ok(mut outcome) => {
            if let Some(failure) = outcome.first_failure.take() {
                error!("[Startup] Units not ready: {failure}");
                rollout_failure.get_or_insert(failure);
            }
            failed_files = Some(outcome.failed_files);
        }
        Err(e) => {
            error!("[Startup] Units not ready: {e}");
            rollout_failure.get_or_insert(e);
        }
    }
    let mut deposited = HashSet::new();
    for pod in resolved {
        let failed_units = pod.unverified_units(failed_files.as_ref());
        if failed_units.is_empty() {
            deposited.insert(pod.project_id.as_str());
            continue;
        }
        error!("[Startup] Repairing incomplete deposit for {}", pod.slug);
        if let Err(e) =
            mode::deposit::repair_unrecorded_units(&state.podman, unit_paths, &failed_units).await
        {
            error!("[Startup] Repair of {} failed: {e}", pod.slug);
            rollout_failure.get_or_insert(e);
        }
    }
    // Whether the shared network's rendering verifiably
    // landed: a boot gesture on a pod whose network (or any
    // own Unit) is not deposited would recycle a surviving
    // deployment into a crippled one (review of PR #63). A
    // host whose pods join no shared network has none to
    // miss, only the batch itself to have verifiably run.
    let shared_network = mode::units::shared_network(state.podman.channel());
    let shared_network_deposited = failed_files.as_ref().is_some_and(|failed| {
        use crate::domain::units::quadlet::Quadlet;
        shared_network
            .as_ref()
            .is_none_or(|network| !failed.contains(&network.file_name()))
    });
    // A `fadogen` network created before its current
    // options were rendered keeps the old ones for good,
    // its generated service creating with `--ignore`. It is
    // removed only once its file verifiably landed, or the
    // next pod start would create it again from the old
    // one and every launch would repeat the stop. Every
    // deposited pod is named, a refused or ghost one too,
    // since the stop of the network service takes down
    // whatever requires it. A pass that blocked a pod
    // leaves the network alone: a start would bring that
    // pod back against the guard that blocked it. A host
    // whose pods join no shared network reconciles none. Nor does a pass
    // that left a pod to another gesture, which the stop would interrupt.
    if shared_network.is_some()
        && every_project_free
        && shared_network_deposited
        && ghost_blocked.is_empty()
        && stale_blocked.is_empty()
    {
        match mode::projects::deposited_pod_services(&unit_paths.reference_dir) {
            Ok(pod_services) => {
                let network =
                    mode::units::reconcile_shared_network(&state.podman, &pod_services).await;
                if let Some(e) = network.failure {
                    error!("[Startup] Network options not reconciled: {e}");
                    rollout_failure.get_or_insert(e);
                }
                // The pods it took down ran before this
                // pass and come back now, failure or not:
                // every gesture below then reads the states
                // a pass without it would have read.
                if let Err(e) =
                    mode::units::start_services(&state.podman, &network.pods_to_start).await
                {
                    error!("[Startup] Pods not started after the network removal: {e}");
                    rollout_failure.get_or_insert(e);
                }
            }
            Err(e) => {
                error!("[Startup] Deposited pods not listed: {e}");
                rollout_failure.get_or_insert(e);
            }
        }
    }

    Deposit {
        ghost_blocked,
        stale_blocked,
        deposited,
        shared_network_deposited,
    }
}
