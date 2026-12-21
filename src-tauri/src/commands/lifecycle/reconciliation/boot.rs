use super::*;

impl Rollout<'_> {
    pub(super) async fn boot_remaining(
        &self,
        states_observed: bool,
        rollout_failure: &mut Option<ServiceError>,
    ) {
        let state = self.state;
        let resolved = self.resolved;
        let needing = self.needing;
        let boot_pending = self.boot_pending;
        let unit_paths = self.unit_paths;

        // The boot-pending pods the reconciliation loop did not
        // handle: their marker is already current (no gesture,
        // no marking), or the observation failed and the loop
        // was skipped entirely, `start` is a no-op and
        // `restart` a recycle on a pod that actually runs, so
        // driving them on an unobserved state is safe.
        let gestured: HashSet<&str> = if states_observed {
            needing.iter().map(|pod| pod.slug.as_str()).collect()
        } else {
            HashSet::new()
        };
        for pod in resolved
            .iter()
            .filter(|pod| !gestured.contains(pod.slug.as_str()))
        {
            let Some(gesture) = boot_pending.get(&pod.slug) else {
                continue;
            };
            // A pod reaching this loop has a CURRENT marker: a
            // skipped boot gesture must invalidate it, or the
            // next launch, its inventory repaired and complete
            //, would find neither boot_pending nor needing nor
            // the marker-less fallback, and the switched-on pod
            // would stay down for good (review of PR #63).
            // Returns the invalidation failure so the caller
            // can chain it: a marker surviving the skip would
            // exclude the down pod from every relaunch once the
            // in-memory error dies with the process (review of
            // PR #63).
            let skip_and_invalidate = |reason: &str| -> Option<ServiceError> {
                error!("[Startup] Pod {}: {reason}, boot gesture skipped", pod.slug);
                match mode::projects::clear_applied_marker(&unit_paths.reference_dir, &pod.slug) {
                    Ok(()) => None,
                    Err(e) => {
                        error!(
                            "[Startup] Applied marker of {} not invalidated: {e}",
                            pod.slug
                        );
                        Some(ServiceError::InitFailed(format!(
                            "the applied marker of {} could not be invalidated: {e}",
                            pod.slug
                        )))
                    }
                }
            };
            if self.deposit.ghost_blocked.contains(&pod.slug) {
                // No invalidation: the ghost guard blocks the
                // deposit too, and the next launch's sweep
                // retry re-decides from intact state.
                error!(
                    "[Startup] Pod {}: slug held by a ghost, boot gesture skipped",
                    pod.slug
                );
                continue;
            }
            if self.deposit.stale_blocked.contains(&pod.slug) {
                if let Some(e) = skip_and_invalidate("stale members not removed") {
                    chain_failure(rollout_failure, e);
                }
                continue;
            }
            let fully_deposited = self.deposit.complete(pod);
            if !fully_deposited {
                // A restart here would stop the surviving
                // deployment and bring it back without its
                // missing member: the deposit failure already
                // surfaced, and the cleared marker makes the
                // next launch retry (review of PR #63).
                if let Some(e) = skip_and_invalidate("not fully deposited") {
                    chain_failure(rollout_failure, e);
                }
                continue;
            }
            // Observed immediately before the gesture, like
            // the reconciliation loop: an `inactive` pod was
            // deliberately stopped since the boot and keeps its
            // stop, a `failed` boot is still retried (review
            // of PR #63). Unobservable: nothing is driven, the
            // failure persists and the next launch retries.
            match mode::units::observe_unit_states(
                &state.podman,
                std::slice::from_ref(&pod.pod_unit()),
            )
            .await
            {
                Ok(states) if states.first().map(String::as_str) == Some("inactive") => {
                    // InvocationID arbitrates like the
                    // reconciliation loop: present, the pod ran
                    // and its manual stop is preserved; absent,
                    // the boot missed it and the ADR 0017
                    // exception drives it (review of PR #63).
                    match mode::units::service_ran_since_boot(&state.podman, &pod.pod_service())
                        .await
                    {
                        Ok(true) => {
                            info!(
                                "[Startup] Pod {} stopped since the boot: gesture skipped",
                                pod.slug
                            );
                            continue;
                        }
                        Ok(false) => {}
                        Err(e) => {
                            error!("[Startup] Pod {} invocation not read: {e}", pod.slug);
                            rollout_failure.get_or_insert(e);
                            continue;
                        }
                    }
                }
                Ok(_) => {}
                Err(e) => {
                    error!(
                        "[Startup] Pod {} not observed before its boot gesture: {e}",
                        pod.slug
                    );
                    rollout_failure.get_or_insert(ServiceError::MachineUnavailable(e.to_string()));
                    continue;
                }
            }
            let mut outcome = gesture.drive(&state.podman, pod).await;
            // A recreated Machine boots this pod on fresh
            // volumes: its Garage member has a configuration,
            // written above, and a cluster nobody initialized.
            // The pod's marker is current, so no later launch
            // would come back to it: the initialization runs
            // here, and its failure is the gesture's, handled
            // below like a start that did not land (ADR 0025).
            if outcome.is_ok() {
                // A member stopped by hand since the boot ran
                // nothing: the marker goes, so a later pass
                // comes back to a cluster nobody initialized.
                outcome = match mode::garage_member::finish(&state.podman, pod).await {
                    Ok(mode::garage_member::Finished::Settled) => Ok(()),
                    Ok(mode::garage_member::Finished::Pending) => {
                        mode::projects::clear_applied_marker(&unit_paths.reference_dir, &pod.slug)
                            .map_err(ServiceError::from)
                    }
                    Err(e) => Err(e),
                };
            }
            match outcome {
                Ok(()) => {
                    // Repaired: a pending gesture failure for
                    // this project is resolved by the completed
                    // boot gesture (review of PR #63).
                    state
                        .clear_project_reconciliation_error(&pod.project_id)
                        .await;
                }
                Err(e) => {
                    error!("[Startup] Pod {} not started after the boot: {e}", pod.slug);
                    rollout_failure.get_or_insert(e);
                    // The pod's marker was current, so nothing
                    // would retry this failed boot gesture: on
                    // the next launch the remote inventory is
                    // complete again and neither `needing` nor
                    // `boot_pending` would include the pod.
                    // Invalidating the marker keeps it in the
                    // reconciliation's sight (review of PR #63).
                    if let Err(e) =
                        mode::projects::clear_applied_marker(&unit_paths.reference_dir, &pod.slug)
                    {
                        error!(
                            "[Startup] Applied marker of {} not invalidated: {e}",
                            pod.slug
                        );
                        chain_failure(
                            rollout_failure,
                            ServiceError::InitFailed(format!(
                                "the applied marker of {} could not be \
invalidated: {e}",
                                pod.slug
                            )),
                        );
                    }
                }
            }
        }
    }
}
