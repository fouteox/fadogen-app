use super::*;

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
    birth_write: Option<&projects::BirthWrite>,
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

pub(super) async fn run(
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

    let mut native_builds = target
        .born_native_builds()
        .unwrap_or_else(NativeBuilds::all_served);
    let mut members_pending = target.is_birth();
    let mut ensured_images: Option<Vec<String>> = None;
    let mut probed_images: Option<Vec<String>> = None;
    let mut birth_write: Option<projects::BirthWrite> = None;
    // The Engine and the Machine are made ready once per gesture, under the
    // lock: two projects entering the Container mode at the same time must
    // not both create the Machine (ADR 0025).
    let mut runtime_ready = false;
    let mut rounds = 0;
    let (pod, _project_guard, _mode_guard) = loop {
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
                birth_write.as_ref(),
                ServiceError::InvalidInput(format!(
                    "project {project_id} kept changing while its images were being pulled; retry"
                )),
            )
            .await;
        }
        let gate = steps.enter_project().await;
        let guard = mode_switch_lock.lock().await;
        // Only the internal reconciliation yields to the project's mode: an
        // explicit target IS the mode decision, and a newer explicit gesture
        // is caught by the birth revision below. A reconciliation of a
        // project that went Native meanwhile has no pod to redeposit, and
        // must not undo the stop that native gesture just ran.
        if !target.is_explicit() && project_mode(pool, project_id).await? == DevMode::Native {
            return Ok(ProjectSwitch::NotInContainerMode);
        }
        // A newer gesture can arrive during any unlocked probe or pull.
        // Check before consuming a reply or asking about a changed .env.
        let expected = birth_write
            .as_ref()
            .map(|write| write.revision)
            .or(revision_before_the_probe.take());
        if let Some(revision) = expected
            && projects::birth_state(pool, project_id).await?.1 != revision
        {
            return Err(ServiceError::GestureSuperseded);
        }
        let Some(enabled) = desired_state(handles, project_id, target).await? else {
            return Ok(ProjectSwitch::NotDeposited);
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

        // Only a current answer can leave work for a future launch.
        if members_pending {
            projects::mark_owed_members(pool, &unit_paths.reference_dir, project_id, native_builds)
                .await?;
            members_pending = false;
        }
        if target.asks_the_platform() {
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
                drop((guard, gate));
                asked = SharedUse {
                    typesense: asked.typesense || current.typesense,
                    garage: asked.garage || current.garage,
                };
                native_builds = steps.native_builds(asked).await;
                members_pending = true;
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
        if target.is_explicit() && birth_write.is_none() {
            birth_write = Some(projects::record_birth_state(pool, project_id, enabled).await?);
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

                return stop::unresolved(handles, project_id, target, steps).await;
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
                drop((guard, gate));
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
                        birth_write.as_ref(),
                        failure,
                    )
                    .await;
                }
                ensured_images = Some(references);
                continue;
            }
            if probed_images.as_ref() != Some(&references) {
                drop((guard, gate));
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
                        birth_write.as_ref(),
                        failure,
                    )
                    .await;
                }
                probed_images = Some(references);
                continue;
            }
            // Re-read the actual file under the lock, including any competing creation.
            if target == ProjectTarget::Container(true) && projects::seed_compiled_env(&pod)? {
                continue;
            }
        }
        break (pod, gate, guard);
    };

    // Keep both guards across the entire commit, including proxy reconciliation.
    apply::commit(handles, project_id, target, steps, &pod).await
}

async fn desired_state(
    handles: &ModeHandles<'_, impl PodmanPort>,
    project_id: &str,
    target: ProjectTarget,
) -> Result<Option<bool>> {
    let &ModeHandles {
        pool, unit_paths, ..
    } = handles;
    Ok(Some(match target {
        // Native switches the pod off: its file and its volumes stay,
        // so coming back is a gesture that switches it on (ADR 0025).
        ProjectTarget::Native => false,
        ProjectTarget::Container(explicit) => explicit,
        // A project created in Container mode is born switched on, and only
        // a pod that is on has members to copy into.
        ProjectTarget::Born { .. } | ProjectTarget::ContainerWithItsData => true,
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
                None => return Ok(None),
            }
        }
    }))
}
