use super::*;

pub(super) struct Batch {
    images: Vec<PinnedImage>,
    pub(super) restarting: HashSet<String>,
}

fn required_images(
    resolved: &[ProjectPod],
    prepull_restarting: &HashSet<String>,
) -> Vec<PinnedImage> {
    // Only workloads this launch can actually
    // restart gate the images: enabled pods and
    // the disabled ones observed active before
    // the pull. An inactive switched-off pod
    // merely needing its marker would otherwise
    // leave the WHOLE rollout pending on an
    // absent image nothing starts, on every
    // launch (review of PR #63).
    let mut running_units = mode::units::delivered_units();
    running_units.extend(
        resolved
            .iter()
            .filter(|pod| {
                eligibility::needs_images(pod.enabled, prepull_restarting.contains(&pod.slug))
            })
            .flat_map(mode::projects::ProjectPod::units),
    );
    mode::images::pinned_images(&running_units)
}

pub(super) async fn pull(state: &AppState, unit_paths: &UnitPaths) -> Option<Batch> {
    // The project pods are redeposited too (a pod is never
    // started at deposit: systemd alone brings the enabled ones
    // back at Machine boot, ADR 0017). This first resolution
    // only feeds the image batch: the authoritative snapshot is
    // re-resolved under the lock after the pull, and a failure
    // THERE is persisted, a persistently failing resolution
    // can never hide behind a successful static pull (review of
    // PR #63).
    // The generation baseline is captured BEFORE the snapshot
    // below is resolved: only a completed full switch bumps it
    // (images_ready), superseding this pull's failure, a
    // baseline read later would adopt the bumped value and let
    // the stale snapshot pass the equality check (review of
    // PR #63). Per-project mutations bump nothing: a pull
    // failure made obsolete by one is filtered by the fresh
    // re-check in the failure arm instead.
    let generation = state
        .image_pull_generation
        .load(std::sync::atomic::Ordering::Relaxed);
    let mut resolved: Vec<mode::projects::ProjectPod> = Vec::new();
    match mode::projects::resolve_project_pods(
        &state.db,
        &unit_paths.reference_dir,
        &unit_paths.php_settings_root,
    )
    .await
    {
        Ok(pods) => {
            // A project whose own spec refuses, a PHP version
            // with no FrankenPHP image, an unreadable .env, is
            // refused ALONE: its failure lands under it, and
            // every other pod is pulled and driven (ADR 0025).
            record_refusals(state, &pods.refused).await;
            resolved = pods.pods;
        }
        Err(e) => error!("[Startup] Project pods not resolved for the pre-pull: {e}"),
    }
    let prepull_needing =
        mode::projects::pods_needing_reconciliation(&resolved, &unit_paths.reference_dir);
    // First snapshot of the reconciliation candidates, BEFORE
    // the pre-pull, feeding ONLY the image batch: the restart
    // below also recycles a disabled pod that is still active
    // (started manually), so its images must be in the batch,
    // or its restart would fall back on the very implicit
    // `Pull=missing` the pre-pull exists to avoid (review of
    // PR #62). The gesture and the marker are decided on a
    // fresh observation after the deposit: an enabled pod can
    // finish its systemd cold boot on the old definition while
    // the potentially long pre-pull runs, and this snapshot
    // alone would then skip its restart yet advance its marker.
    let prepull_restarting: HashSet<String> = if prepull_needing.is_empty() {
        HashSet::new()
    } else {
        let pod_units: Vec<_> = prepull_needing
            .iter()
            .map(|pod| mode::projects::ProjectPod::pod_unit(pod))
            .collect();
        match mode::units::observe_unit_states(&state.podman, &pod_units).await {
            Ok(states) => prepull_needing
                .iter()
                .zip(&states)
                .filter(|(pod, state)| pod_needs_restart(pod, state))
                .map(|(pod, _)| pod.slug.clone())
                .collect(),
            Err(e) => {
                // Unobservable: the fresh observation after
                // the deposit can recover and restart any of
                // them, so every candidate's images are
                // pulled conservatively.
                error!("[Startup] Pods not observed before the pre-pull: {e}");
                prepull_needing.iter().map(|pod| pod.slug.clone()).collect()
            }
        }
    };
    // The images of everything about to run, the static
    // catalog, the switched-on pods and the pods about to be
    // restarted, are made present explicitly, with progress,
    // before the deposit: neither the standalone starts nor the
    // reconciliation restart below may pull hundreds of
    // megabytes implicitly, in silence (ADR 0015).
    let images = required_images(&resolved, &prepull_restarting);
    let prepull_ok =
        match mode::images::ensure_images_present(&state.podman, &images, &state.emitter).await {
            Ok(()) => {
                // The PHP mutation debt lives in its own slot: this
                // purge only resolves a pending pull failure
                // (review of PR #63).
                *state.startup_reconciliation_error.write().await = None;
                true
            }
            Err(e) => {
                error!("[Startup] Images not pre-pulled: {e}");
                // The deferred startup has no caller to surface the
                // failure to: it is recorded for the polled mode
                // status, so the dashboard can say the release
                // reconciliation was skipped instead of showing the
                // old containers as healthy. Unless a newer switch
                // reconciled while this pull ran: its success
                // supersedes this failure. The generation is
                // rechecked under the error lock, images_ready
                // bumps and clears under the same lock, so the
                // check and the publication are one operation and a
                // switch completing in between cannot be overwritten.
                // A per-project mutation completing while the pull
                // was in flight, a toggle pulling the image
                // itself, a deletion sweeping the pod, bumps no
                // generation, yet can have made this failure
                // obsolete: the fresh snapshot is re-checked, and
                // only an image still genuinely missing persists
                // the failure. An unreadable re-check persists
                // conservatively (review of PR #63).
                let still_missing = match mode::projects::resolve_project_pods(
                    &state.db,
                    &unit_paths.reference_dir,
                    &unit_paths.php_settings_root,
                )
                .await
                {
                    Ok(fresh) => mode::images::missing_images(
                        &state.podman,
                        &required_images(&fresh.pods, &prepull_restarting),
                    )
                    .await
                    .map_or(true, |missing| !missing.is_empty()),
                    Err(_) => true,
                };
                let mut stored = state.startup_reconciliation_error.write().await;
                let superseded_by_switch = state
                    .image_pull_generation
                    .load(std::sync::atomic::Ordering::Relaxed)
                    != generation;
                if superseded_by_switch {
                    info!("[Startup] Pull failure superseded by a completed switch");
                } else if !still_missing {
                    // A concurrent mutation made the failed image
                    // moot, but only for the PULL: the rollout
                    // below still has deposits and gestures to run
                    // for every other project, so it PROCEEDS as if
                    // the pull had succeeded instead of silently
                    // skipping the whole reconciliation with no
                    // pending error (review of PR #63).
                    info!(
                        "[Startup] Pull failure superseded by a completed project \
mutation; the rollout proceeds"
                    );
                    *stored = None;
                } else {
                    let app_error: crate::error::AppError = e.into();
                    *stored = crate::state::ReconciliationError::startup(&app_error);
                }
                drop(stored);
                !superseded_by_switch && !still_missing
            }
        };
    // The domain closed the batch BEFORE this branch stored (or
    // cleared) the error: the frontend refreshes the mode
    // status on that completion event, and its refetch can race
    // the write above and read the previous value. Re-published
    // now that the state landed, the extra event only costs a
    // second refetch.
    refresh_status(state);

    prepull_ok.then_some(Batch {
        images,
        restarting: prepull_restarting,
    })
}

pub(super) async fn refresh(
    state: &AppState,
    unit_paths: &UnitPaths,
    batch: &Batch,
) -> Result<Vec<ProjectPod>, ServiceError> {
    // The pre-pull snapshot can be stale by now: a completed
    // switch resolved a FRESHER configuration, a project
    // toggle or deletion reconciled a single pod, or a .env
    // was edited during the potentially long pull.
    // Abandoning the rollout would leave every pending
    // update unapplied while the successful pull already
    // cleared the error (review of PR #63): the snapshot is
    // re-resolved under the lock and the rollout continues,
    // as long as the fresh spec needs no image the batch
    // did not ensure, pulling under the lock is not an
    // option, that rare tail is left to the next launch.
    // Unconditional: a .env edited during the long pull
    // advances no generation counter, yet depositing the
    // pre-edit members would pin obsolete credentials or
    // services until another launch (review of PR #63).
    match mode::projects::resolve_project_pods(
        &state.db,
        &unit_paths.reference_dir,
        &unit_paths.php_settings_root,
    )
    .await
    {
        Ok(fresh) => {
            let ensured: HashSet<String> =
                batch.images.iter().map(PinnedImage::reference).collect();
            // The active-but-disabled pods selected for
            // the batch are restarted below too, and a
            // disabled pod can become stale only in the
            // fresh snapshot (a .env edited during the
            // pull): their fresh images must be covered
            // as well, or the try-restart would fall
            // back on the implicit Pull=missing under the lock.
            let unensured: Vec<crate::domain::units::model::PinnedImage> =
                required_images(&fresh.pods, &batch.restarting)
                    .into_iter()
                    .filter(|image| !ensured.contains(&image.reference()))
                    .collect();
            // An image outside the batch can have been
            // pulled by a concurrent project gesture
            // while this pre-pull ran: only a genuinely
            // absent image leaves the rollout pending,
            // checking presence is cheap and pulls
            // nothing, so it is safe under the lock
            // (review of PR #63). An unreachable check
            // reads as absent conservatively.
            let genuinely_missing = if unensured.is_empty() {
                false
            } else {
                mode::images::missing_images(&state.podman, &unensured)
                    .await
                    .map_or(true, |missing| !missing.is_empty())
            };
            if genuinely_missing {
                // Pulling under the lock is not an
                // option, and the successful pre-pull
                // already cleared the error slot:
                // returning cleanly would report a
                // healthy reconciliation while the old
                // Units keep running (review of
                // PR #63). The pending state is
                // persisted; the dashboard's same-mode
                // retry (or the next launch) pulls the
                // fresh set and reconciles.
                error!(
                    "[Startup] The fresh snapshot needs images the batch did \
                                         not ensure; the rollout is left pending"
                );
                let message = "the project configuration changed while the \
                                         images were being pulled; reconcile the containers from \
                                         the dashboard";
                let failure = publish_failure(state, message.into()).await;
                refresh_status(state);
                return Err(failure);
            }
            record_refusals(state, &fresh.refused).await;
            Ok(fresh.pods)
        }
        Err(e) => {
            // The rollout cannot run on a stale snapshot
            // and the fresh one is unreadable: the error
            // slot says so instead of a silently clean
            // reconciliation.
            error!("[Startup] Superseded snapshot not re-resolved: {e}");
            let failure = publish_failure(state, e.to_string()).await;
            refresh_status(state);
            Err(failure)
        }
    }
}
