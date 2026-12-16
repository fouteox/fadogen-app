use super::*;

/// Validates and persists a project's PHP version, and starts its FPM when
/// the project is native.
///
/// Validation AND persistence run under the mode switch lock: a
/// Native-to-Container transition starting in between could resolve the old
/// version, then let an unsupported one land unvalidated, reported as success
/// while every later bulk resolution fails (review of PR #63). In Container
/// mode a version without a FrankenPHP image cannot run, and a single such
/// project refuses the WHOLE pod resolution: refused before anything is
/// persisted.
///
/// The native line gate is taken alone first, in the order a PHP removal
/// takes it: a gesture making the project native installs or checks the line
/// it read, and a version changed between its plan and its mode write would
/// be committed native with a line nothing installed.
///
/// A project that runs a native Octane server under the locks gets the
/// FrankenPHP of the new version first, installed outside them and before
/// anything is persisted: a version whose FrankenPHP cannot be installed is
/// refused, as its server could not start (ADR 0028).
pub(crate) async fn persist_php_version(
    state: &AppState,
    id: &str,
    project_name: &str,
    version: &str,
) -> Result<Project> {
    let (_line, _mode_guard) = crate::commands::services::native_octane::lock_line_with_frankenphp(
        state,
        crate::commands::services::native_octane::FrankenphpNeed::ProjectVersion { id, version },
    )
    .await?;
    // The project's own mode decides, re-read under the lock: a gesture
    // moving it into the Container mode must not let an unsupported version
    // land unvalidated (review of PR #63).
    let mode = state.projects.service.get_project(id).await?.mode;
    // A native project runs the version on the host: one removed while its
    // FrankenPHP was installed outside the locks is refused here, before
    // anything is persisted (ADR 0028).
    if mode == DevMode::Native
        && version != VERSION_DEFAULT
        && !crate::domain::services::php::manager::is_version_installed(version)
    {
        return Err(
            crate::domain::services::error::ServiceError::VersionNotFound {
                service: crate::domain::services::php::model::DISPLAY_NAME,
                version: version.to_string(),
            }
            .into(),
        );
    }
    if mode == DevMode::Container {
        let concrete = if version == VERSION_DEFAULT {
            crate::domain::services::php::repository::get_default_php_version(&state.db).await?
        } else {
            version.to_string()
        };
        crate::domain::services::mode::images::require_frankenphp_image(project_name, &concrete)?;
    }
    let project = state
        .projects
        .service
        .update_project_php_version(id, version)
        .await?;
    // A native project renders to the PHP-FPM of its version: the FPM must be
    // up before the proxy points at it. Nothing stops, no FPM ever stops for
    // a mode (ADR 0025).
    if mode == DevMode::Native && version != VERSION_DEFAULT {
        php::start_fpm_internal(version, state.php.running_fpm.clone()).await?;
    }
    // A native Octane server runs on the PHP and the FrankenPHP of its
    // version: it starts again on the new one (ADR 0028).
    if crate::commands::services::native_octane::wants_native_octane(&project) {
        crate::commands::services::native_octane::restart_native_octane(state, id).await?;
    }
    Ok(project)
}

pub(super) async fn update_project(
    id: String,
    php_version: Option<String>,
    state: State<'_, AppState>,
) -> Result<Project> {
    let mut project = state.projects.service.get_project(&id).await?;
    let previous_php_version = project.php_version.clone();

    if let Some(ref version) = php_version {
        project = persist_php_version(&state, &id, &project.name, version).await?;

        if let Err(e) =
            reconcile_project_caddyfile(&state.db, &id, state.caddy.running.clone()).await
        {
            warn!(
                "[Projects] Failed to update Caddy config for project '{}': {}",
                project.name, e
            );
        }

        // Written before the pod gesture: a reconciliation failure below
        // surfaces as an `Err`, and the persisted version and the tree must
        // already agree by then (review of PR #63).
        if let Err(e) = crate::domain::projects::versions_file::write_tool_versions_file(
            std::path::Path::new(&project.path),
            &project.php_version,
        ) {
            warn!(
                "[Projects] Failed to write .tool-versions file for project '{}': {}",
                project.name, e
            );
        } else {
            // The page's own version change just rewrote both the row and
            // `.tool-versions`: a pending PHP-repair failure for this
            // project is repaired by it (review of PR #63).
            state
                .clear_project_error_scoped(&id, crate::state::ProjectErrorScope::PhpRepair)
                .await;
        }

        // A deposited pod keeps serving the old FrankenPHP image until its
        // Units are redeposited: the update re-runs the gesture with
        // `desired: None`, which follows the state the reference copy
        // records, re-read under the gesture's own lock, so an explicit
        // switch-off overlapping this update can never be resurrected by
        // it (review of PR #63). A switched-on pod is redeposited and
        // restarted, a switched-off one gets fresh copies and stays down,
        // a never-deposited one is left alone. Any failure surfaces: the
        // version IS persisted and a retry of the same update is safe, but
        // the UI must not confirm a runtime change that was not applied
        // (review of PR #63). A version without a FrankenPHP image slipping
        // past the validation through a racing transition additionally
        // rolls the update back, permanent, it would block every later
        // resolution.
        match crate::commands::services::mode::switch_project_target(
            &state,
            &id,
            crate::domain::services::mode::manager::ProjectTarget::ContainerRecorded,
        )
        .await
        {
            Ok(crate::domain::services::mode::manager::ProjectSwitch::Applied) => {
                // This internal reconciliation fully repaired the pod: a
                // pending gesture failure would otherwise keep demanding a
                // retry for work that completed (review of PR #63). The
                // neutral completion event refreshes the cached per-project
                // switch states, the arbitration can have flipped the
                // recorded copy with no pull (hence no event) involved
                // (review of PR #63).
                state.clear_project_reconciliation_error(&id).await;
                state.emitter.emit_serialized(
                    crate::shared::constants::events::MODE_IMAGE_PULL_COMPLETE,
                    &crate::shared::events::ImagePullComplete { batch: 0 },
                );
            }
            // NotDeposited (or a raced Native switch) deposited and started
            // nothing: a pending born-on rollout failure keeps its recovery
            // signal (review of PR #63).
            Ok(_) => {}
            Err(
                failure @ crate::error::AppError::Service(
                    crate::domain::services::error::ServiceError::NoFrankenphpImage { .. },
                ),
            ) => {
                state
                    .projects
                    .service
                    .update_project_php_version(&id, &previous_php_version)
                    .await?;
                if let Err(e) = crate::domain::projects::versions_file::write_tool_versions_file(
                    std::path::Path::new(&project.path),
                    &previous_php_version,
                ) {
                    warn!(
                        "[Projects] Failed to restore .tool-versions for project '{}': {}",
                        project.name, e
                    );
                }
                return Err(failure);
            }
            Err(e) => {
                // The version IS persisted and the frontend's error refetch
                // will display it as current, leaving no same-value retry
                // action on the select: the pending reconciliation is
                // recorded under THIS project, its own successful toggle,
                // internal retry or deletion then clears it, where a
                // global entry would outlive all three (review of PR #63).
                state.record_project_reconciliation_error(&id, &e).await;
                return Err(e);
            }
        }
    }

    Ok(project)
}
