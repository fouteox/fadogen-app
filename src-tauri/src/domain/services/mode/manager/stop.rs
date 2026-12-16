use super::*;

pub(super) async fn unresolved(
    handles: &ModeHandles<'_, impl PodmanPort>,
    project_id: &str,
    target: ProjectTarget,
    steps: &mut impl ProjectSwitchSteps,
) -> Result<ProjectSwitch> {
    let &ModeHandles {
        pool,
        podman,
        unit_paths,
        ..
    } = handles;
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
                let names =
                    crate::domain::units::catalog::project_unit_file_names(&slug, &volume_key);
                if let Err(failure) = projects::blind_remove_identity(
                    podman,
                    &unit_paths.reference_dir,
                    &slug,
                    &names,
                )
                .await
                {
                    log::warn!("[Mode] Blind removal of {slug}'s residue failed: {failure}");
                    // Durable, like the deposited-copy failure
                    // paths: the in-memory error dies with the
                    // process while the durable flag already
                    // reads OFF, so nothing else would remember
                    // the possibly-running remote pod, the
                    // token routes the next resolution through
                    // the replayed-OFF stop (review of PR #63).
                    // A token that cannot be written is chained:
                    // the retry would not survive a relaunch.
                    let failure = remember_stop(unit_paths, &slug, failure);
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

    let native = (target == ProjectTarget::Native && first_failure.is_none()).then_some(
        transition::NativeReturn {
            slug: &slug,
            octane: false,
        },
    );
    transition::finish(handles, project_id, steps, native, first_failure).await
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
    if let Err(failure) =
        units::redeposit_raw_file(podman, &file_name, &stripped, &unit_paths.reference_dir).await
    {
        log::warn!(
            "[Mode] Degraded redeposit of {file_name} failed: re-pinned to the ON copy, no stop"
        );
        repin(podman, unit_paths, &file_name, &content).await;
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
        return Err(
            restore_on_failure(podman, unit_paths, slug, &file_name, &content, failure).await,
        );
    }
    // The stale stop-pending token of an earlier failed OFF is resolved by
    // this successful degraded stop, left standing, a bulk reconciliation
    // would later stop a manually started pod as a still-failed OFF; a
    // consumption failure propagates like the regular path (review of
    // PR #63).
    clear_stop(unit_paths, slug)?;
    Ok(true)
}

pub(super) async fn recorded(
    handles: &ModeHandles<'_, impl PodmanPort>,
    pod: &projects::ProjectPod,
    failed_units: &[crate::domain::units::model::Unit],
) -> Result<()> {
    let &ModeHandles {
        podman, unit_paths, ..
    } = handles;
    // The OFF state IS recorded (the `.pod` advanced): a member whose
    // copy failed is repaired first, and the stop still runs,
    // suppressing it would leave the pod active with OFF recorded, and
    // the next startup's try-restart would keep it alive for good
    // (review of PR #63).
    let mut off_failure: Option<ServiceError> = None;
    if !failed_units.is_empty()
        && let Err(failure) =
            super::super::deposit::repair_unrecorded_units(podman, unit_paths, failed_units).await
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
            if let Err(e) = clear_stop(unit_paths, &pod.slug) {
                log::warn!("[Mode] {e}");
                off_failure.get_or_insert(e);
            }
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

            Err(restore_on_failure(
                podman,
                unit_paths,
                &pod.slug,
                &pod_file,
                &on_rendering,
                stop_failure,
            )
            .await)
        }
    }
}

async fn repin(
    podman: &impl PodmanPort,
    unit_paths: &UnitPaths,
    file_name: &str,
    content: &str,
) -> bool {
    if let Err(revert) =
        units::redeposit_raw_file(podman, file_name, content, &unit_paths.reference_dir).await
    {
        log::warn!("[Mode] Re-pinning {file_name} to its ON copy failed: {revert}");
        // The Machine may be unreachable entirely: at least the HOST
        // copy keeps (or regains) the ON state, so the next launch
        // re-resolves the project as ON and reconciles (review of
        // PR #63).
        if let Err(e) = units::write_reference_copy(&unit_paths.reference_dir, file_name, content) {
            log::warn!("[Mode] ON copy of {file_name} not restored: {e}");
            return false;
        }
    }
    true
}

fn clear_stop(unit_paths: &UnitPaths, slug: &str) -> Result<()> {
    super::super::markers::clear_stop_pending(&unit_paths.reference_dir, slug).map_err(|e| {
        ServiceError::InitFailed(format!(
            "the stop-pending token of {slug} could not be consumed: {e}"
        ))
    })
}

fn remember_stop(unit_paths: &UnitPaths, slug: &str, failure: ServiceError) -> ServiceError {
    match super::super::markers::mark_stop_pending(&unit_paths.reference_dir, slug) {
        Ok(()) => failure,
        Err(e) => ServiceError::InitFailed(format!(
            "{failure}; the stop-pending token of {slug} could not be written: {e}"
        )),
    }
}

/// If neither copy can be restored, the durable token is the only record
/// of the missing stop across a restart.
async fn restore_on_failure(
    podman: &impl PodmanPort,
    unit_paths: &UnitPaths,
    slug: &str,
    file_name: &str,
    content: &str,
    failure: ServiceError,
) -> ServiceError {
    if repin(podman, unit_paths, file_name, content).await {
        failure
    } else {
        remember_stop(unit_paths, slug, failure)
    }
}
