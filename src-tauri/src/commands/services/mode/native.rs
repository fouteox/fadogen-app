use super::*;

/// Whether a shared service's metadata probe proves this platform serves no
/// binary for it. Only a 404 does: it is the answer of a file that was never
/// published for this platform and architecture. Every other failure leaves
/// the question open, and an open question is not a warning.
fn platform_serves<T>(probe: crate::domain::services::error::Result<T>) -> bool {
    match probe {
        Ok(_) => true,
        Err(crate::domain::services::error::ServiceError::Infra(
            crate::infra::error::InfraError::NotFound(_),
        )) => false,
        Err(e) => {
            log::warn!("[Mode] Shared service metadata unreadable, not reported as missing: {e}");
            true
        }
    }
}

/// How long a shared service's metadata probe may take. The download
/// client behind it allows minutes and retries, sized for archives: a host
/// that accepts the connection and stalls would hold a creation form or a
/// mode menu for as long.
const SHARED_PROBE_DEADLINE: std::time::Duration = std::time::Duration::from_secs(10);

/// [`platform_serves`] over a probe bounded by `deadline`. A probe dropped
/// at its deadline leaves the question open like any other failure.
async fn platform_serves_within<T>(
    deadline: std::time::Duration,
    probe: impl Future<Output = crate::domain::services::error::Result<T>>,
) -> bool {
    match tokio::time::timeout(deadline, probe).await {
        Ok(answer) => platform_serves(answer),
        Err(_) => {
            log::warn!("[Mode] Shared service metadata unanswered, not reported as missing");
            true
        }
    }
}

/// The one read of what this platform serves natively, behind both the plan
/// of a way back and the announcement of a creation form (ADR 0025). The
/// datastore metadata is the cached one, fetched once. A 404 is the only
/// answer that says this platform has no binary of a shared service: an
/// offline machine, a timeout or a 500 say nothing about the platform, and
/// must not fabricate a warning that would then demand a validation for a
/// plan nobody can trust.
pub(super) async fn read_native_builds(
    state: &AppState,
    probes: SharedUse,
) -> Result<(ServicesMetadata, NativeBuilds)> {
    let metadata = state.datastore.service.require_metadata().await?;
    // Independent questions, asked together: the slower one is all a form
    // waits for.
    let (typesense, garage) = tokio::join!(
        async {
            !probes.typesense
                || platform_serves_within(
                    SHARED_PROBE_DEADLINE,
                    crate::domain::services::typesense::download::fetch_metadata(),
                )
                .await
        },
        async {
            !probes.garage
                || platform_serves_within(
                    SHARED_PROBE_DEADLINE,
                    crate::domain::services::garage::download::fetch_metadata(),
                )
                .await
        },
    );
    let builds = NativeBuilds::read(&metadata, typesense, garage);
    Ok((metadata, builds))
}

/// [`read_native_builds`] for whoever shapes a pod from it, a project
/// gesture or a Container-mode creation. The read fails as a whole when the
/// datastore metadata cannot be had: nothing was learnt of the platform
/// then, and an open question is not a missing build.
pub(crate) async fn native_builds_or_served(state: &AppState, asked: SharedUse) -> NativeBuilds {
    match read_native_builds(state, asked).await {
        Ok((_, builds)) => builds,
        Err(e) => {
            log::warn!("[Mode] Native builds unread, the pod takes no new member: {e}");
            NativeBuilds::all_served()
        }
    }
}

/// Reads the plan's inputs and computes it. This runs on every mode menu,
/// and the versions a platform serves do not move between two clicks. Only
/// the shared services the project actually uses are probed.
pub(super) async fn native_switch_plan(
    state: &AppState,
    project_id: &str,
) -> Result<(projects::ProjectNativeInputs, NativeSwitchPlan)> {
    let inputs =
        projects::native_plan_inputs(&state.db, &app_unit_paths()?.reference_dir, project_id)
            .await?;
    let probes = SharedUse {
        typesense: inputs.derived.shared.typesense,
        garage: inputs.derived.shared.s3_endpoint.is_some(),
    };
    let (metadata, builds) = read_native_builds(state, probes).await?;
    let php_metadata = php_metadata_for(state, &inputs.php_version).await?;
    let php = php_metadata
        .as_ref()
        .map_or(PhpLine::Installed, |metadata| {
            PhpLine::missing(&inputs.php_version, metadata)
        });
    let listening = tokio::task::spawn_blocking(port_check::listening_ports)
        .await
        .map_err(|e| ServiceError::InitFailed(format!("the ports could not be read: {e}")))??;
    let plan = native_plan::build_plan(&native_plan::NativePlanInputs {
        derived: &inputs.derived,
        installed: &inputs.installed,
        listening: &listening,
        neighbours: &inputs.neighbours,
        deposited_database: inputs.deposited_database.clone(),
        deposited_cache: inputs.deposited_cache.clone(),
        copy_due: inputs.copy_due,
        metadata: &metadata,
        typesense_available: builds.typesense,
        garage_available: builds.garage,
        php,
    });
    Ok((inputs, plan))
}

/// The PHP metadata the plan reads for a version no native build of is
/// installed, `None` for one that is: a project that needs nothing never
/// waits on it. The cache lives as long as the app, so a version it does not
/// list, perhaps published since, earns one fresh read before the plan
/// refuses the way back; an unreachable network keeps the cached answer. A
/// version listed past its end of life stays there, no read changes it.
async fn php_metadata_for(
    state: &AppState,
    version: &str,
) -> Result<Option<HashMap<String, PhpVersionMeta>>> {
    if PhpLine::is_installed(version, php::manager::is_version_installed) {
        return Ok(None);
    }
    let cached = versioned_runtime::require_metadata(&state.php.service).await?;
    if !matches!(PhpLine::missing(version, &cached), PhpLine::Unserved(_)) {
        return Ok(Some(cached));
    }
    match versioned_runtime::refresh_metadata(&state.php.service).await {
        Ok(fresh) => Ok(Some(fresh)),
        Err(e) => {
            log::warn!("[Mode] PHP metadata not refreshed, the cached one stands: {e}");
            Ok(Some(cached))
        }
    }
}

/// Everything the plan asks for, run before the switch itself: a refusal
/// here leaves the project exactly where it was, in its pod, with nothing
/// installed and nothing written (ADR 0025).
///
/// The plan is recomputed here rather than carried from the preview: this
/// is the only truth that acts, and what the developer validated is that
/// the machine may gain these services, an instance installed meanwhile
/// simply makes the plan smaller.
///
/// Answers the project's gate, entered before its `.env` and its data move
/// and held by the caller until the switch is over: a pod switched off, or
/// a second way back, in the middle of the copy would leave the native
/// database emptied.
pub(super) async fn apply_native_plan(
    state: &AppState,
    project_id: &str,
    accepted: bool,
) -> Result<tokio::sync::OwnedMutexGuard<()>> {
    let (inputs, plan) = native_switch_plan(state, project_id).await?;
    plan.require_consent(accepted)?;
    // First: the project renders to the PHP-FPM of its version the moment
    // the switch completes, and the services below serve nothing without it.
    // A version another gesture installed since the plan was read is the
    // install done, not a failure.
    if let Some(version) = &plan.php_install {
        match state
            .php
            .service
            .download_version(&state.emitter, version)
            .await
        {
            Ok(()) | Err(ServiceError::AlreadyInstalled(_)) => {}
            Err(e) => return Err(e.into()),
        }
    }
    // The FPM starts here, while the project still runs in its pod: one
    // that cannot start refuses the switch instead of leaving a Native
    // project nothing serves. The `default` sentinel follows the default
    // version, whose FPM runs for every launch.
    if inputs.php_version != VERSION_DEFAULT {
        php::start_fpm_internal(&inputs.php_version, state.php.running_fpm.clone()).await?;
    }
    // A project with Octane on comes back to its own server, which runs on
    // the FrankenPHP of its version (ADR 0028): installed here, outside the
    // mode lock the switch holds, and one that cannot be refuses the switch.
    let project = state.projects.service.get_project(project_id).await?;
    if !project.server.is_compiled() && project.octane {
        crate::commands::services::native_octane::prepare_frankenphp(state, &inputs.php_version)
            .await?;
    }
    for install in &plan.installs {
        state
            .datastore
            .service
            .install_service(
                &state.emitter,
                install.service_type,
                &install.major,
                install.port,
                true,
            )
            .await?;
    }
    // The project renders to these instances the moment the switch
    // completes, and its data is about to be written there: each one has to
    // be running, and running under Fadogen, whether it was just installed
    // or was there all along.
    for instance in &plan.instances {
        state
            .datastore
            .service
            .ensure_running(&state.emitter, instance)
            .await?;
    }
    let gate = state.projects.gates.enter(project_id).await;
    // Last, and only once every instance runs: a `.env` pointing at a port
    // nothing listens on is worse than one still pointing at the old one.
    native_plan::apply_env_writes(&inputs.project_path, &plan.env_writes).await?;
    copy_data_back(state, project_id).await?;
    Ok(gate)
}

/// The project's data follows it out of its pod (ADR 0025). Last of the
/// plan, so a copy that fails refuses the switch while the project still
/// runs in its pod, its target reloaded from the backup and its pod as the
/// copy found it.
async fn copy_data_back(state: &AppState, project_id: &str) -> Result<()> {
    Ok(data_copy::copy_back_to_native(
        &state.podman,
        &state.db,
        &app_unit_paths()?,
        project_id,
        &state.datastore.service.running_ids().await,
        &state.emitter,
        Platform::current(),
    )
    .await?)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn not_found() -> ServiceResult<()> {
        Err(crate::domain::services::error::ServiceError::Infra(
            crate::infra::error::InfraError::NotFound("metadata.json".to_string()),
        ))
    }

    #[tokio::test(start_paused = true)]
    async fn a_probe_that_never_answers_is_an_open_question_within_its_deadline() {
        // A host that accepts the connection and stalls must not hold a
        // form or a mode menu for the download client's own minutes: the
        // probe is dropped at its deadline, and says nothing of the platform.
        let deadline = std::time::Duration::from_millis(20);
        let started = tokio::time::Instant::now();
        let stalled = std::future::pending::<ServiceResult<()>>();
        assert!(platform_serves_within(deadline, stalled).await);
        assert_eq!(started.elapsed(), deadline);
    }

    #[tokio::test]
    async fn a_probe_answered_in_time_keeps_its_answer() {
        let deadline = std::time::Duration::from_secs(5);
        assert!(platform_serves_within(deadline, async { Ok(()) }).await);
        assert!(!platform_serves_within(deadline, async { not_found() }).await);
    }
}
