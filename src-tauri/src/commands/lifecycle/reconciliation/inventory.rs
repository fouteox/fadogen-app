use super::*;

pub(super) struct Inventory {
    pub(super) remote_listing: Option<HashSet<String>>,
    pub(super) boot_pending: HashMap<String, BootGesture>,
}

pub(super) async fn observe(
    state: &AppState,
    unit_paths: &UnitPaths,
    resolved: &[ProjectPod],
    driver: ReconcileDriver,
    machine_booted: bool,
    rollout_failure: &mut Option<ServiceError>,
) -> Result<Inventory, ServiceError> {
    // A recreated Machine can be started by the user before
    // Fadogen launches: it is observed Running (machine_booted
    // stays false), yet its Quadlet directory lost some or
    // all deposited files, systemd started nothing (or
    // only a crippled subset) at that boot and the
    // redeposit's daemon-reload never will. The remote
    // inventory is read BEFORE the redeposit fills the
    // directory, per file and per Unit: a pod whose ANY
    // emitted Unit was missing, a lost member `.container`
    // included, could not boot whole, and `start` on its
    // possibly-active-but-incomplete service would reload
    // nothing: it is restarted; a pod that was complete is
    // merely started when the app itself booted the
    // Machine, a no-op where systemd already did (review of
    // PR #63). An unreadable inventory starts nothing
    // beyond the app-booted case, the user may have
    // stopped pods deliberately, and the next launch
    // retries.
    // The pre-pull succeeded and cleared the startup
    // error, but the rollout, stale removal, deposit AND
    // pod gestures, is the other half of the
    // reconciliation: its first failure is collected here
    // and persisted once below, or the dashboard would
    // show the old containers as healthy while the release
    // rollout silently failed. No generation check needed:
    // mode_switch_lock is held.
    // A previous launch could not read its pre-deposit
    // inventory: pods its Machine boot left down may still
    // be down with current markers, invisible to every
    // gesture below. The error stays persisted until the
    // user's Container retry clears the token (review of
    // PR #63).
    // The user's own reconciliation IS the gesture the
    // token asks for: it reads it as nothing and consumes
    // it below (ADR 0025), where the launch can only
    // publish it.
    if driver == ReconcileDriver::Startup {
        match mode::markers::inventory_unread(&unit_paths.reference_dir) {
            Ok(true) => {
                rollout_failure.get_or_insert(ServiceError::InitFailed(
                    "the Quadlet inventory could not be read at a previous \
launch; reconcile the containers from the dashboard"
                        .into(),
                ));
            }
            Ok(false) => {}
            // Indeterminate: the token may exist,
            // reporting clean could strand a pod that
            // missed its boot (review of PR #63).
            Err(e) => {
                rollout_failure.get_or_insert(ServiceError::InitFailed(format!(
                    "the inventory-unread token could not be read: {e}"
                )));
            }
        }
    }
    // The listing is kept beyond the boot-gesture decision:
    // it is the remote half of the deposit short-circuit
    // below (issue #58), an unreadable listing simply
    // deposits everything, the pre-#58 behavior.
    let remote_listing: Option<HashSet<String>> =
        match mode::units::quadlet_dir_listing(&state.podman).await {
            Ok(remote) => Some(remote),
            Err(e) => {
                // With no inventory, a recreated Machine's
                // enabled-but-inactive pods would silently
                // stay down for good: the next launch sees
                // a complete inventory and a current marker
                // (review of PR #63). The failure is
                // persisted so the dashboard offers the
                // same-mode retry.
                error!("[Startup] Quadlet directory not probed: {e}");
                rollout_failure.get_or_insert(e);
                None
            }
        };
    let boot_pending: HashMap<String, BootGesture> = match &remote_listing {
        Some(remote) => {
            // A Machine that booted during this launch,
            // or a recreated one whose directory holds
            // no Fadogen file, booted with nothing to
            // start: ADR 0017's boot exception, planned
            // by `mode::boot::plan`, which owes nothing
            // on a host without a Machine.
            let mode::boot::BootPlan {
                virgin_machine,
                gestures: mut pending,
                incomplete,
            } = mode::boot::plan(state.podman.channel(), machine_booted, remote, resolved);
            if virgin_machine
                && let Err(error) = mode::database::invalidate_receipts(&unit_paths.reference_dir)
            {
                let failure = publish_failure(state, error.to_string()).await;
                return Err(failure);
            }
            // Incomplete pods on an already-running,
            // non-virgin Machine: only one actually
            // observed running is recycled onto the
            // redeposited files, an inactive one keeps
            // its manual stop, the fresh files simply
            // wait for its next start (review of
            // PR #63). An unobservable state schedules
            // nothing and persists instead.
            if !incomplete.is_empty() {
                let pod_units: Vec<_> = incomplete
                    .iter()
                    .map(|pod| mode::projects::ProjectPod::pod_unit(pod))
                    .collect();
                match mode::units::observe_unit_states(&state.podman, &pod_units).await {
                    Ok(states) => {
                        for (pod, pod_state) in incomplete.iter().zip(states) {
                            if pod_needs_restart(pod, &pod_state) {
                                pending.insert(pod.slug.clone(), BootGesture::Restart);
                            } else {
                                info!(
                                    "[Startup] Pod {} incomplete but                                                          stopped: manual stop preserved",
                                    pod.slug
                                );
                            }
                        }
                    }
                    Err(e) => {
                        error!("[Startup] Incomplete pods not observed: {e}");
                        rollout_failure
                            .get_or_insert(ServiceError::MachineUnavailable(e.to_string()));
                    }
                }
            }
            pending
        }
        None => {
            if machine_booted {
                // The unreadable directory may hold only
                // part of a pod: after the redeposit
                // fills the missing definitions, `start`
                // would not recycle an already-active
                // incomplete service, only `restart`
                // reloads it onto the complete files
                // (review of PR #63).
                resolved
                    .iter()
                    .filter(|pod| pod.enabled)
                    .map(|pod| (pod.slug.clone(), BootGesture::Restart))
                    .collect()
            } else {
                // No boot gesture can be scheduled with
                // no inventory, and the next launch
                // reads a complete post-deposit
                // inventory: whether a down pod missed
                // the Machine boot or was stopped by
                // hand is lost for good. Invalidating
                // markers would make the fallback
                // restart revive manually stopped pods
                // (ADR 0017): instead a host token
                // keeps the error re-persisted at every
                // launch until the user's own Container
                // retry, whose explicit start gestures
                // repair any pod the lost boot left
                // down, clears it (review of PR #63).
                if let Err(e) = mode::markers::mark_inventory_unread(&unit_paths.reference_dir) {
                    // The token IS the durable half of
                    // this branch: depositing without it
                    // would hand the next launch a
                    // complete inventory and a current
                    // marker, with the in-memory error
                    // dead with this process, a lost
                    // boot would never be retried. The
                    // rollout aborts: nothing deposited,
                    // the inventory stays incomplete and
                    // the next launch retries whole
                    // (review of PR #63).
                    error!("[Startup] Inventory-unread token not written: {e}");
                    let message = format!("the inventory-unread token could not be written: {e}");
                    let failure = publish_failure(state, message).await;
                    refresh_status(state);
                    return Err(failure);
                }
                HashMap::new()
            }
        }
    };
    Ok(Inventory {
        remote_listing,
        boot_pending,
    })
}
