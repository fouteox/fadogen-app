use super::*;

/// Resolves the pods the local stack owes into the specs the deposit
/// renders. Allocates and persists a published port for projects that never
/// had one (ADR 0014).
///
/// Only the Container-mode projects are covered (ADR 0025): the desired
/// state comes from the host reference copy of the pod file when one exists
/// (its `[Install]` section is the source of truth, ADR 0017), arbitrated
/// against the durable birth flag.
///
/// A project that never deposited anything is skipped unless its row carries
/// a birth intent or a stop-pending token: the desired state of a
/// never-deposited pod comes from a user gesture, not from launching the app
/// (ADR 0017).
pub async fn resolve_project_pods(
    pool: &SqlitePool,
    reference_dir: &Path,
    php_settings_root: &Path,
) -> Result<ResolvedPods> {
    let repo = SqliteProjectRepository::new(pool.clone());
    let projects = repo
        .get_all()
        .await
        .map_err(|e| ServiceError::InvalidInput(e.to_string()))?;

    let mut shared = SharedResolution::default();
    let mut pods = Vec::with_capacity(projects.len());
    let mut refused = Vec::new();
    for project in projects {
        // A missing tree is a stale row, not a blocker: the probe would
        // otherwise recreate the directory through the bind mount. Caddy
        // applies the same tolerance.
        if !Path::new(&project.path).exists() {
            log::warn!(
                "[Mode] Project {} has no tree at {}, its pod is skipped",
                project.name,
                project.path
            );
            continue;
        }
        let id = project.id.clone();
        let name = project.name.clone();
        match resolve_listed_project(
            pool,
            &repo,
            project,
            php_settings_root,
            reference_dir,
            &mut shared,
        )
        .await
        {
            Ok(Some(pod)) => pods.push(pod),
            Ok(None) => {}
            // Refused alone: the failure is recorded under ITS project and
            // every other pod is still resolved and driven (ADR 0025).
            Err(failure) => {
                log::warn!("[Mode] Project {name} is refused alone: {failure}");
                refused.push((id, failure));
            }
        }
    }
    Ok(ResolvedPods { pods, refused })
}

/// One project of the bulk resolution: `None` when nothing is owed for it.
async fn resolve_listed_project(
    pool: &SqlitePool,
    repo: &SqliteProjectRepository,
    project: Project,
    php_settings_root: &Path,
    reference_dir: &Path,
    shared: &mut SharedResolution,
) -> Result<Option<ProjectPod>> {
    let slug = slug_from_local_url(&project)?;
    let key = project_key(&project)?;
    let desired = desired_state(reference_dir, &slug, &key)?;
    let stop_pending = crate::domain::services::mode::markers::stop_pending(reference_dir, &slug)
        .map_err(|e| {
        ServiceError::InitFailed(format!("unreadable stop-pending token of {slug}: {e}"))
    })?;

    // Only a container project is owed anything here (ADR 0025): a project
    // becomes native only once its pod is verifiably off, so a native row can
    // never name a pod this pass would have to drive.
    if project.mode == DevMode::Native {
        return Ok(None);
    }

    // A copy-less project with a recorded born-on intent IS a pending first
    // deposit: its birth gesture failed before any copy landed and the
    // in-memory error died with the process, the rollout must deposit it,
    // not skip it (review of PR #63). A copy-less project with a
    // stop-pending token is a degraded OFF whose blind removal failed: its
    // remote pod can still be running and enabled, and the rollout must
    // finish that stop instead of skipping the project (review of PR #63).
    if desired.is_none() && !project.container_born_on && !stop_pending {
        return Ok(None);
    }
    // First deposit: a project created through Fadogen in Container mode is
    // born switched on, the intent lives in the row and survives any failed
    // birth gesture (review of PR #63). A copy DIVERGING from the flag after
    // at least one explicit gesture means the latest gesture failed past its
    // durable intent (the flag is written first, the copy only advances on
    // success): the intent is honored over the surviving opposite-valued
    // copy, or a full retry would silently resurrect the pre-gesture state
    // (review of PR #63). With no gesture ever recorded (revision 0), the
    // copy stays authoritative.
    let (enabled, replayed_off) = match desired {
        Some(recorded) if recorded != project.container_born_on => {
            // An indeterminate revision read must not pass for "no gesture
            // ever": redepositing the old recorded state on a transient
            // failure would silently drop the latest toggle intent while the
            // retry reports clean (review of PR #63).
            let (_, revision) = repo
                .birth_state(&project.id)
                .await
                .map_err(|e| ServiceError::InvalidInput(e.to_string()))?;
            let enabled = arbitrate_desired(recorded, project.container_born_on, revision);
            // The flag won an OFF over an ON copy: the original OFF gesture
            // failed before its stop, and this pass must finish it (review
            // of PR #63).
            (enabled, recorded && !enabled)
        }
        // Copy and flag agree, but a stop-pending token remembers an OFF
        // whose stop (and both reversions) failed: this pass must still
        // finish that stop (review of PR #63).
        Some(recorded) => (recorded, !recorded && stop_pending),
        // Copy-less: the durable flag is the latest intent, and a copy-less
        // OFF with a stop-pending token needs a STOP, not the try-restart a
        // plain OFF deposit gets (review of PR #63).
        None => (
            project.container_born_on,
            !project.container_born_on && stop_pending,
        ),
    };
    Ok(Some(
        resolve_pod(
            pool,
            repo,
            &project,
            php_settings_root,
            reference_dir,
            PodIdentity {
                slug,
                volume_key: key,
                enabled,
                replayed_off,
                // A bulk resolution is never a birth: the deposited copy of
                // a born project already records its engine.
                born_cache: None,
                // Nor does it ever ask the network: a member already
                // deposited stays, and only a project gesture adds one
                // (ADR 0025).
                native_builds: NativeBuilds::all_served(),
            },
            shared,
        )
        .await?,
    ))
}

/// Resolves one project into its pod spec, the desired state forced to
/// `enabled`: the toggle IS the desired-state gesture (ADR 0017), so the
/// reference copy is not consulted. Unlike the bulk resolution, a missing
/// tree is an error, the gesture targets that very project, and skipping it
/// would silently do nothing.
pub async fn resolve_project_pod(
    pool: &SqlitePool,
    php_settings_root: &Path,
    reference_dir: &Path,
    project_id: &str,
    enabled: bool,
    born_cache: Option<CacheEngine>,
    native_builds: NativeBuilds,
) -> Result<ProjectPod> {
    let repo = SqliteProjectRepository::new(pool.clone());
    let project = repo
        .get_by_id(project_id)
        .await
        .map_err(|e| ServiceError::InvalidInput(e.to_string()))?;
    if !Path::new(&project.path).exists() {
        return Err(ServiceError::InvalidInput(format!(
            "project {} has no tree at {}",
            project.name, project.path
        )));
    }
    let slug = slug_from_local_url(&project)?;
    let key = project_key(&project)?;
    let mut shared = SharedResolution::default();
    resolve_pod(
        pool,
        &repo,
        &project,
        php_settings_root,
        reference_dir,
        PodIdentity {
            slug,
            volume_key: key,
            enabled,
            replayed_off: false,
            born_cache,
            native_builds,
        },
        &mut shared,
    )
    .await
}
