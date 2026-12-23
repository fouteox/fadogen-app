use super::*;

/// Copies a project's data into its members at the gesture that brings it
/// into the Container mode (ADR 0025), and at the retry of a gesture whose
/// copy could not land.
///
/// `entering` is that first condition: a redeposit, or a switch-on of a
/// project already in that mode, must never overwrite the volumes the
/// members have been writing to. A copy is due when the gesture enters,
/// when the member's copy-due token stands, or when its backup does. A
/// project with nothing that can cross, no member, cache keys with no
/// prefix of their own, no native instance of a member's own engine and
/// major on the shared port, or one that does not hold the project's
/// database, switches without a copy, and says so.
pub async fn copy_into_member(
    handles: &ModeHandles<'_, impl PodmanPort>,
    pod: &ProjectPod,
    unit_paths: &UnitPaths,
    entering: bool,
) -> Result<()> {
    let installed = datastore_repo::get_all_services(handles.pool)
        .await
        .map_err(|e| ServiceError::InvalidInput(e.to_string()))?;
    let backups = &unit_paths.data_backup_dir;
    let database = DataCopy::of_pod(
        pod,
        &installed,
        CopyDirection::ToContainer,
        backups,
        handles.platform,
    );
    let cache = CacheCopy::of_pod(
        pod,
        &installed,
        CopyDirection::ToContainer,
        backups,
        handles.platform,
    );
    // The token a failed entry left is what says a member is still owed
    // its data, where no backup was ever taken (issue #205). Read per
    // member: a member whose copy landed has been written to since, and the
    // retry the other one is owed must not copy over it.
    let reference_dir = &unit_paths.reference_dir;
    // A volume recreated since its copy landed, a Machine removed and
    // created again, is owed its data like a member never filled
    // (issue #360).
    copy_witness::mark_lost_copies(handles.podman, reference_dir, &pod.slug, &pod.volume_key)
        .await?;
    let owed = copy_due::of_project(reference_dir, &pod.slug, &pod.volume_key)?;
    let mut project = ProjectCopy::default();
    let database_due = database
        .as_ref()
        .filter(|copy| entering || owed.database || copy.member_copy().is_due());
    let cache_due = cache
        .as_ref()
        .filter(|copy| entering || owed.cache || copy.member_copy().is_due());
    // The volume each copy is about to land in is witnessed BEFORE the
    // copy, so a later return can tell it from a volume recreated empty.
    // Witnessed after, a witness that could not be written would leave a
    // landed copy, its token consumed, with nothing that ever retries it.
    // Before, a witness that cannot be written refuses the copies: their
    // tokens stand and the next gesture tries both again. A copy that then
    // fails leaves its token, which still says the member is owed.
    let witnessed: Vec<(CopyMember, String)> = pod
        .data_volumes()
        .into_iter()
        .filter(|(member, _)| match member {
            CopyMember::Database => database_due.is_some(),
            CopyMember::Cache => cache_due.is_some(),
        })
        .collect();
    let witness = copy_witness::record(
        handles.podman,
        reference_dir,
        &pod.slug,
        &pod.volume_key,
        &witnessed,
    )
    .await;
    let witness_written = witness.is_ok();
    if let Err(e) = witness {
        project.record(Err(e));
    }
    let database_settled = match database_due {
        Some(_) if !witness_written => false,
        Some(copy) => {
            let outcome = copy_database(handles.podman, copy, handles.emitter).await;
            let copied = outcome.is_ok();
            project.record(outcome);
            copied
        }
        // Nothing of this member can cross, or nothing is owed to it.
        None => true,
    };
    let cache_settled = match cache_due {
        Some(_) if !witness_written => false,
        Some(copy) => {
            let outcome = copy_cache(handles.podman, copy, handles.emitter).await;
            let copied = outcome.is_ok();
            project.record(outcome);
            copied
        }
        None => true,
    };
    // A token is consumed once its member's copy has landed, or once it is
    // settled that nothing of that member crosses. One that cannot be
    // consumed surfaces: left standing, it would make the next gesture copy
    // the native data over what the member has written since.
    for (member, settled) in [
        (CopyMember::Database, database_settled),
        (CopyMember::Cache, cache_settled),
    ] {
        if settled
            && let Err(e) = copy_due::clear(reference_dir, &pod.slug, &pod.volume_key, member)
        {
            project.record(Err(ServiceError::InitFailed(format!(
                "the copy-due token of {} could not be consumed: {e}",
                pod.slug
            ))));
        }
    }
    project.close(handles.emitter, &pod.project_id, &pod.slug, entering)
}

/// Copies a project's data back out of its pod, on the state the native
/// switch plan has just settled: the `.env` it rewrote and the instances it
/// installed, never what preceded them (ADR 0025).
///
/// A member with nothing that can cross comes back without a copy, which
/// the plan already announced and which this says again. A copy that fails
/// refuses the switch while the project still runs in its pod.
pub async fn copy_back_to_native(
    podman: &impl PodmanPort,
    pool: &SqlitePool,
    unit_paths: &UnitPaths,
    project_id: &str,
    emitter: &EventEmitter,
    platform: Platform,
) -> Result<()> {
    let mut inputs =
        projects::native_plan_inputs(pool, &unit_paths.reference_dir, project_id).await?;
    // A member whose volume was recreated since its copy landed holds none
    // of the project's data: it is owed its data again, and the native
    // instance stays the only truth (issue #360).
    if copy_witness::mark_lost_copies(
        podman,
        &unit_paths.reference_dir,
        &inputs.slug,
        &inputs.volume_key,
    )
    .await?
    {
        inputs.copy_due =
            copy_due::of_project(&unit_paths.reference_dir, &inputs.slug, &inputs.volume_key)?;
    }
    let backups = &unit_paths.data_backup_dir;
    let database = NativeReturnCopy::read(&inputs, &unit_paths.reference_dir, platform)?;
    let cache = NativeReturnCache::read(&inputs, platform);
    let mut project = ProjectCopy::default();
    // A member whose copy-due token stands was never filled: the native
    // instance is still the only truth of its data, and copying the member
    // back would destroy it. It comes back without a copy, which the plan
    // announced, and the switch consumes the token once the project is
    // native (ADR 0025).
    for member in CopyMember::ALL {
        if inputs.copy_due.of(member) {
            log::info!(
                "[Mode] {member:?} member of {} never received its data, it comes back without a copy",
                inputs.slug
            );
        }
    }
    if let Some(read) = database.as_ref().filter(|_| !inputs.copy_due.database) {
        project.record(copy_database(podman, &read.copy(backups), emitter).await);
    }
    if let Some(read) = cache.as_ref().filter(|_| !inputs.copy_due.cache) {
        project.record(copy_cache(podman, &read.copy(backups), emitter).await);
    }
    project.close(emitter, project_id, &inputs.slug, true)
}

/// What became of a project's members at one switch. A project has two of
/// them and one gesture: the page listens for exactly one closing event,
/// and what the developer needs to know is whether any of their data
/// crossed.
#[derive(Default)]
pub(super) struct ProjectCopy {
    copied: bool,
    failure: Option<ServiceError>,
}

impl ProjectCopy {
    pub(super) fn record(&mut self, outcome: Result<Crossing>) {
        match outcome {
            Ok(Crossing::Landed) => self.copied = true,
            Ok(Crossing::NothingToCopy) => {}
            // The first failure is the one that surfaces, exactly as the
            // gesture around it keeps its own: a member that could not
            // cross does not stop the other from trying.
            Err(failure) => {
                self.failure.get_or_insert(failure);
            }
        }
    }

    /// Closes the gesture with one outcome. `switching` is whether this
    /// gesture is the one that carries the project across: a redeposit
    /// that had nothing to copy says nothing, where a project entering the
    /// Container mode, or coming back from it, is told its data stayed
    /// where it was.
    pub(super) fn close(
        self,
        emitter: &EventEmitter,
        project_id: &str,
        slug: &str,
        switching: bool,
    ) -> Result<()> {
        let outcome = match (&self.failure, self.copied) {
            (Some(_), _) => typed_events::DataCopyOutcome::Failed,
            (None, true) => typed_events::DataCopyOutcome::Copied,
            (None, false) => {
                if !switching {
                    return Ok(());
                }
                log::info!("[Mode] Project {slug} switched without a data copy");
                typed_events::DataCopyOutcome::Skipped
            }
        };
        emitter.emit_serialized(
            events::MODE_DATA_COPY_COMPLETE,
            &typed_events::DataCopyComplete {
                project_id: project_id.to_string(),
                outcome,
            },
        );
        match self.failure {
            Some(failure) => Err(failure),
            None => Ok(()),
        }
    }
}
