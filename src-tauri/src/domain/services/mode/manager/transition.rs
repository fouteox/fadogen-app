use super::*;

pub(super) async fn enter_container(
    handles: &ModeHandles<'_, impl PodmanPort>,
    project_id: &str,
    target: ProjectTarget,
    steps: &mut impl ProjectSwitchSteps,
    pod: &projects::ProjectPod,
) -> Result<CopyOccasion> {
    let pool = handles.pool;
    let unit_paths = handles.unit_paths;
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
    let entering = if target.is_container() && target.is_explicit() {
        let entering = project_mode(pool, project_id).await? == DevMode::Native;
        // A tree the Machine names otherwise holds caches the host side
        // compiled with its own paths, the generation of a birth included:
        // purged before anything moves, a failure being the last refusal
        // while the project still runs where it did (ADR 0014).
        if !pod.server.is_compiled()
            && (entering || target.is_birth())
            && handles.platform.path_naming() != PathNaming::Identity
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
            mark_copy_due(&unit_paths.reference_dir, pod)?;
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

    Ok(match target {
        _ if entering => CopyOccasion::Entering,
        ProjectTarget::ContainerWithItsData => CopyOccasion::Requested,
        _ => CopyOccasion::Settling,
    })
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

    let project = projects::load_project(handles.pool, project_id).await?;
    if project.server.is_compiled() || project.mode != DevMode::Container {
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

pub(super) struct NativeReturn<'a> {
    pub slug: &'a str,
    pub octane: bool,
}

/// Both normal and degraded stops commit native mode only after the pod is off.
/// Keep going through proxy reconciliation even if an individual service fails.
pub(super) async fn finish(
    handles: &ModeHandles<'_, impl PodmanPort>,
    project_id: &str,
    steps: &mut impl ProjectSwitchSteps,
    resume: Option<NativeReturn<'_>>,
    mut first_failure: Option<ServiceError>,
) -> Result<ProjectSwitch> {
    if let Some(native) = resume
        && let Err(failure) = resume_native(handles, project_id, native, steps).await
    {
        log::warn!("[Mode] Returning to native services failed: {failure}");
        first_failure.get_or_insert(failure);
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

async fn resume_native(
    handles: &ModeHandles<'_, impl PodmanPort>,
    project_id: &str,
    native: NativeReturn<'_>,
    steps: &mut impl ProjectSwitchSteps,
) -> Result<()> {
    purge_before_native(handles, project_id, steps).await?;
    set_project_mode(handles.pool, project_id, DevMode::Native).await?;
    forget_copy_due(&handles.unit_paths.reference_dir, native.slug, project_id);
    let project = projects::load_project(handles.pool, project_id).await?;
    if project.server.is_compiled() {
        return Ok(());
    }
    let fpm = if project.php_version == crate::domain::projects::model::VERSION_DEFAULT {
        Ok(())
    } else {
        steps.ensure_project_fpm(&project.php_version).await
    };
    // The pod is stopped: an Octane project's own server starts now,
    // before the proxy renders the project to it (ADR 0028). One that
    // does not start turns Octane off, and the proxy below renders
    // the project to the FPM started above.

    if native.octane {
        let octane = steps.start_native_octane().await;
        return fpm.and(octane);
    }
    fpm
}
