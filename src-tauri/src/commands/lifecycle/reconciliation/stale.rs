use super::*;

impl Rollout<'_> {
    pub(super) async fn reconcile_stale(
        &self,
        prepull_restarting: &HashSet<String>,
        rollout_failure: &mut Option<ServiceError>,
    ) -> bool {
        let state = self.state;
        let needing = self.needing;
        let boot_pending = self.boot_pending;
        let unit_paths = self.unit_paths;

        // A pod can outlive the app shutdown on an old
        // configuration (a .env edited while the app was
        // closed, a rollout that failed after its files
        // landed). The pods whose applied marker does not
        // record the current rendering are restarted when they
        // actually run, the reconciliation restart ADR 0015
        // prescribes, and marked applied only when their every
        // Unit verifiably landed and the gesture succeeded, so
        // any failure here is retried at the next launch. A
        // stopped pod is marked without a start: the app never
        // starts a pod at launch (ADR 0017), and it picks the
        // deposited files up on its next start. The observation
        // is fresh, taken after the deposit: a pod that went
        // active or inactive during the pre-pull is seen as it
        // is now, a pod gone active whose images were not in
        // the batch (a manual start during the pull) falls back
        // on the `Pull=missing` net. An unobservable list skips
        // the loop entirely, markers untouched, retried at the
        // next launch.
        let pod_states: Option<Vec<String>> = if needing.is_empty() {
            Some(Vec::new())
        } else {
            let pod_units: Vec<_> = needing
                .iter()
                .map(|pod| mode::projects::ProjectPod::pod_unit(pod))
                .collect();
            match mode::units::observe_unit_states(&state.podman, &pod_units).await {
                Ok(states) => Some(states),
                Err(e) => {
                    // The stale pods keep running unreconciled
                    // and the successful pre-pull already
                    // cleared the error slot: persisted, so the
                    // dashboard offers the same-mode retry
                    // (review of PR #63).
                    error!("[Startup] Pods not observed for reconciliation: {e}");
                    rollout_failure.get_or_insert(ServiceError::MachineUnavailable(e.to_string()));
                    None
                }
            }
        };
        let states_observed = pod_states.is_some();
        if let Some(states) = pod_states {
            for (pod, pod_state) in needing.iter().zip(states) {
                if self.deposit.ghost_blocked.contains(&pod.slug) {
                    error!(
                        "[Startup] Pod {}'s slug is held by a ghost, gesture skipped",
                        pod.slug
                    );
                    continue;
                }
                if self.deposit.stale_blocked.contains(&pod.slug) {
                    error!(
                        "[Startup] Pod {}'s stale members not removed, gesture skipped",
                        pod.slug
                    );
                    continue;
                }
                let fully_deposited = self.deposit.complete(pod);
                if let Some(gesture) = mode::projects::stale_gesture(pod, &pod_state) {
                    if !fully_deposited {
                        // Restarting onto incomplete or mixed
                        // Quadlets would stop a working pod and
                        // bring it back crippled: the deposit
                        // failure already surfaced, the marker
                        // stays pending and the next launch
                        // retries whole (review of PR #63).
                        error!(
                            "[Startup] Pod {} not fully deposited, restart skipped",
                            pod.slug
                        );
                        continue;
                    }
                    if gesture == mode::projects::StaleGesture::TryRestart
                        && !prepull_restarting.contains(&pod.slug)
                    {
                        // Active but stale only in the FRESH
                        // snapshot (a .env edited during the
                        // pull): its newly required images were
                        // never in the batch, and a try-restart
                        // would pull implicitly under the mode
                        // lock, deferred like the full switch
                        // defers, the pending failure keeping
                        // the retry advertised (review of
                        // PR #63).
                        error!(
                            "[Startup] Pod {} became stale during the pull: \
gesture deferred",
                            pod.slug
                        );
                        rollout_failure.get_or_insert(ServiceError::InitFailed(format!(
                            "pod {} became stale while the images were being \
pulled; its reconciliation is deferred",
                            pod.slug
                        )));
                        continue;
                    }
                    let driven = gesture.drive(&state.podman, pod).await;
                    let outcome = if gesture == mode::projects::StaleGesture::Stop {
                        // A pending token is consumed by the
                        // success, folded into the result like
                        // the switch: a surviving token repeats
                        // this stop forever while the rollout
                        // reads clean (review of PR #63).
                        driven.and_then(|()| {
                            mode::markers::clear_stop_pending(&unit_paths.reference_dir, &pod.slug)
                                .map_err(|e| {
                                    ServiceError::InitFailed(format!(
                                        "the stop-pending token of {} could not \
be consumed: {e}",
                                        pod.slug
                                    ))
                                })
                        })
                    } else {
                        driven
                    };
                    if let Err(e) = outcome {
                        // The Units panel only observes the
                        // static catalog: a failed project-pod
                        // gesture would otherwise be invisible.
                        error!("[Startup] Pod {} not restarted: {e}", pod.slug);
                        rollout_failure.get_or_insert(e);
                        continue;
                    }
                } else if let Some(gesture) = boot_pending.get(&pod.slug) {
                    if !fully_deposited {
                        // The redeposit itself failed for this
                        // pod (or the shared network): a boot
                        // gesture would bring it up incomplete.
                        // The deposit failure already surfaced;
                        // the marker stays pending and the next
                        // launch retries.
                        error!(
                            "[Startup] Pod {} not fully deposited, boot gesture skipped",
                            pod.slug
                        );
                        continue;
                    }
                    // The pod could not boot whole: started (a
                    // complete pod on an app-booted Machine) or
                    // restarted (a Unit was missing remotely,
                    // an active-but-incomplete service reloads
                    // nothing on `start`), the boot semantics
                    // ADR 0017 delegates to systemd, exercised
                    // once here. The marker only advances on
                    // success, so a failed gesture stays
                    // visibly pending instead of reading as
                    // applied (review of PR #63).
                    // A boot gesture only applies to a pod
                    // that did not deliberately stop since the
                    // boot: the user can `systemctl --user
                    // stop` inside the Machine during the long
                    // pull. `inactive` alone cannot tell that
                    // manual stop from a pod the boot never
                    // started (the ADR 0017 exception that MUST
                    // start): systemd's InvocationID arbitrates
                    //, present, the pod ran and its stop is
                    // preserved; absent, the boot missed it and
                    // the gesture proceeds. A `failed` state is
                    // always retried; an unobservable one
                    // drives nothing and persists (review of
                    // PR #63).
                    let manually_stopped = if pod_state == "inactive" {
                        match mode::units::service_ran_since_boot(&state.podman, &pod.pod_service())
                            .await
                        {
                            Ok(ran) => ran,
                            Err(e) => {
                                error!("[Startup] Pod {} invocation not read: {e}", pod.slug);
                                rollout_failure.get_or_insert(e);
                                continue;
                            }
                        }
                    } else {
                        false
                    };
                    if manually_stopped {
                        info!(
                            "[Startup] Pod {} stopped since the boot: gesture skipped",
                            pod.slug
                        );
                    } else {
                        let outcome = gesture.drive(&state.podman, pod).await;
                        if let Err(e) = outcome {
                            error!("[Startup] Pod {} not started after the boot: {e}", pod.slug);
                            rollout_failure.get_or_insert(e);
                            continue;
                        }
                    }
                } else if pod.enabled
                    && fully_deposited
                    && !match mode::projects::has_applied_marker(
                        &unit_paths.reference_dir,
                        &pod.slug,
                    ) {
                        Ok(present) => present,
                        Err(e) => {
                            // Indeterminate marker: neither a
                            // prior success nor its absence,
                            // no gesture, no marking, the error
                            // persists and the next launch
                            // retries (review of PR #63).
                            error!("[Startup] Applied marker of {} unreadable: {e}", pod.slug);
                            rollout_failure.get_or_insert(ServiceError::InitFailed(format!(
                                "unreadable applied marker of {}: {e}",
                                pod.slug
                            )));
                            continue;
                        }
                    }
                {
                    // An enabled pod observed inactive with NO
                    // marker at all: no gesture ever succeeded
                    // for it, a start that failed at a switch
                    // or a previous launch. Restarted here (a
                    // no-op nothing runs), the continuation of
                    // that failed gesture rather than a launch
                    // deciding on its own; a pod stopped by
                    // hand keeps its marker and is never
                    // revived (review of PR #63).
                    if let Err(e) = mode::units::restart_services(
                        &state.podman,
                        std::slice::from_ref(&pod.pod_service()),
                    )
                    .await
                    {
                        error!("[Startup] Pod {} not restarted: {e}", pod.slug);
                        rollout_failure.get_or_insert(e);
                        continue;
                    }
                }
                // The shared network gates the marker too: with
                // fadogen.network failed, the enabled pod's start
                // retry above was skipped, and a current marker
                // would hide it from every future launch
                // (review of PR #63).
                if fully_deposited {
                    // The schema dump rides on the same boundary
                    // as the gesture's (issue #153): a launch has
                    // no copy to wait for, so it follows the
                    // reconciliation directly.
                    let finished =
                        match mode::database::finish(&state.podman, &unit_paths.reference_dir, pod)
                            .await
                        {
                            // A member still owed its data gets it from
                            // the copy the serving check replays, which
                            // the tables of a dump loaded before it
                            // would hold back.
                            Ok(())
                                if mode::copy_due::of_project(
                                    &unit_paths.reference_dir,
                                    &pod.slug,
                                    &pod.volume_key,
                                )
                                .is_ok_and(|due| due.database) =>
                            {
                                Ok(())
                            }
                            Ok(()) => mode::schema_dump::load_into_member(&state.podman, pod)
                                .await
                                .map(|_| ()),
                            Err(e) => Err(e),
                        };
                    if let Err(e) = finished {
                        // A failed load keeps its own kind, which
                        // the page translates.
                        let error: AppError = match &e {
                            ServiceError::SchemaLoadFailed { name, detail } => {
                                ServiceError::SchemaLoadFailed {
                                    name: name.clone(),
                                    detail: detail.clone(),
                                }
                                .into()
                            }
                            _ => ServiceError::InitFailed(e.to_string()).into(),
                        };
                        state
                            .record_project_reconciliation_error(&pod.project_id, &error)
                            .await;
                        // Surfaced: silently missing, every
                        // later launch restarts the healthy
                        // pod against the same failure while
                        // the dashboard reads clean (review of
                        // PR #63).
                        error!(
                            "[Startup] Reconciliation of {} did not complete: {e}",
                            pod.slug
                        );
                        rollout_failure.get_or_insert(ServiceError::InitFailed(format!(
                            "the reconciliation of {} did not complete: {e}",
                            pod.slug
                        )));
                    } else {
                        // This pod's reconciliation completed:
                        // a pending gesture failure recorded
                        // before this rollout is repaired, and
                        // keeping it would demand a retry for
                        // work already done (review of PR #63).
                        state
                            .clear_project_reconciliation_error(&pod.project_id)
                            .await;
                    }
                }
            }
        }
        states_observed
    }
}
