//! Tauri commands for PHP management.

use crate::AppState;
use crate::domain::services::core::versioned_runtime;
use crate::domain::services::error::ServiceError;
use crate::domain::services::php::manager::{
    is_version_installed, start_fpm_internal, stop_fpm_internal,
};
use crate::domain::services::php::model::{DISPLAY_NAME, FpmStatus, PhpVersion};
use crate::error::Result;
use crate::infra::paths;
use crate::runtime_commands;
use crate::shared::constants::events;
use crate::shared::events as typed_events;
use tauri::State;

runtime_commands!(php, php, PhpVersion);

/// Validates that a PHP version is installed, returning an error if not.
fn require_installed(version: &str) -> Result<()> {
    if !is_version_installed(version) {
        return Err(ServiceError::VersionNotFound {
            service: DISPLAY_NAME,
            version: version.to_string(),
        }
        .into());
    }
    Ok(())
}

/// Sets the default PHP version.
#[tauri::command]
#[specta::specta]
pub async fn set_default_php_version(version: String, state: State<'_, AppState>) -> Result<()> {
    require_installed(&version)?;
    // Validation and persistence run under the mode switch lock, exactly
    // like a project's own version change: every default-version project
    // resolves its pod image from this setting, and a container project on
    // the default without a FrankenPHP image would refuse its resolution,
    // refused before anything is persisted (review of PR #63).
    let mut deferred_failure: Option<crate::error::AppError> = None;
    // Raised only when the RECOVERY itself failed (the marker rewrite
    // below): a repaired mutation whose original error was transient must
    // not be tagged as unrepaired debt (review of PR #63).
    let mut mutation_unrepaired = false;
    let container_default = {
        // A native Octane server on the default starts again on the
        // FrankenPHP of the new one, installed outside the mode lock. The
        // need is read again under the lock, so a project on the default
        // that turns Octane on meanwhile has it too. A default whose
        // FrankenPHP cannot be installed is refused before anything is
        // persisted, as a project's own version change is (ADR 0028).
        let _mode_guard = crate::commands::services::native_octane::lock_with_frankenphp(
            &state,
            crate::commands::services::native_octane::FrankenphpNeed::NewDefault(&version),
        )
        .await?;
        // An unreadable listing must not pass for "no container project":
        // that would skip the image guard, persist an unsupported default
        // and report success (review of PR #63).
        let container_default = state
            .projects
            .service
            .has_container_projects_on_default_php()
            .await?;
        if container_default {
            crate::domain::services::mode::images::require_frankenphp_image_for_default(&version)?;
        }
        if let Err(failure) = state
            .php
            .service
            .switch_default(&version, &state.caddy.running)
            .await
        {
            // The database half can have committed before the marker (or
            // the native orchestration) failed: in Container mode the UI
            // then reads the new default while default-version pods keep
            // the old image, and selecting the already-current value is no
            // retry. Detected by re-reading the persisted default; the
            // pods are reconciled below anyway, then the original failure
            // surfaces (review of PR #63).
            let committed = container_default
                && crate::domain::services::php::repository::get_default_php_version(&state.db)
                    .await
                    .is_ok_and(|current| current == version);
            if !committed {
                return Err(failure.into());
            }
            // The marker half may be what failed: rewritten from the
            // committed value so shell `php` keeps resolving (review of
            // PR #63); a still-failing write is chained.
            let failure: crate::error::AppError = failure.into();
            deferred_failure = Some(
                match crate::domain::services::core::markers::set_default(
                    crate::domain::services::php::model::SERVICE_ID,
                    &version,
                ) {
                    Ok(()) => failure,
                    Err(e) => {
                        mutation_unrepaired = true;
                        crate::domain::services::error::ServiceError::InitFailed(format!(
                            "{failure}; the default marker could not be rewritten: {e}"
                        ))
                        .into()
                    }
                },
            );
        }
        // Reverb serves the default PHP and runs in either mode (ADR 0025),
        // so it is restarted whatever the mode says: gated on Native it
        // would keep serving the old default for every Container-mode
        // project. Restarted under the SAME acquisition as the switch
        // above, so no mode gesture interleaves (review of PR #63).
        crate::domain::services::orchestration::restart_php_dependents(
            &state.emitter,
            &state.db,
            &state.reverb,
        )
        .await?;
        // A native Octane server runs on the PHP and the FrankenPHP of its
        // version: a project on the default starts again on the new one
        // (ADR 0028).
        crate::commands::services::native_octane::restart_default_version_native_octane(&state)
            .await;
        container_default
    };

    // A deposited default-version pod keeps serving the old image until it
    // is redeposited: re-run the gesture with `desired: None` for every
    // project on the default version, like a project version change does.
    // The default IS persisted; a reconciliation failure surfaces so the
    // UI cannot confirm a runtime change that was not applied, and a retry
    // of the same gesture is safe (review of PR #63).
    if container_default && let Err(e) = reconcile_default_version_projects(&state).await {
        // Combined with the deferred recovery failure: an early return
        // would hide the marker problem behind the pod one, and the
        // advertised same-mode retry only reconciles pods (review of
        // PR #63).
        deferred_failure = Some(match deferred_failure.take() {
            Some(original) => {
                crate::domain::services::error::ServiceError::InitFailed(format!("{original}; {e}"))
                    .into()
            }
            None => e,
        });
    }

    match deferred_failure {
        Some(failure) => {
            // Durable: the database half committed, the frontend hides the
            // same-value action, and the mutation error dies with a
            // remount, the slot keeps the unrepaired marker (or pod)
            // failure visible in every mode (review of PR #63). An
            // unrepaired mutation is tagged apart: mode switches and
            // image-ready retries clear the Startup-owned slot without
            // rewriting the marker, and the shell shim would keep naming
            // the wrong binary behind a clean dashboard (review of PR #63).
            if mutation_unrepaired {
                state
                    .record_php_mutation_reconciliation_error(&failure)
                    .await;
            } else {
                // This mutation completed end-to-end, but an older PHP
                // debt may name rows a broken removal left pinned, which
                // this mutation never touched: the FULL repair is rerun,
                // and only its sound completion clears the pending
                // PhpMutation debt (review of PR #63). Only the pod
                // reconciliation failure remains here.
                repair_php_default_state(&state).await;
                state.record_startup_reconciliation_error(&failure).await;
            }
            Err(failure)
        }
        None => {
            repair_php_default_state(&state).await;
            Ok(())
        }
    }
}

/// Records a PhpRepair debt for every project whose `.tool-versions` write
/// failed after its row committed: no pod gesture retries the file, only a
/// successful version change on the project's page, the startup repair
/// resetting it again, or the deletion clears it (review of PR #63).
async fn record_tool_version_file_failures(state: &crate::AppState, failures: &[(String, String)]) {
    for (project_id, detail) in failures {
        let failure: crate::error::AppError =
            crate::domain::services::error::ServiceError::InitFailed(format!(
                "the project's .tool-versions could not be rewritten and still names the \
                 removed PHP version: {detail}"
            ))
            .into();
        state
            .record_project_error_scoped(
                project_id,
                &failure,
                crate::state::ProjectErrorScope::PhpRepair,
            )
            .await;
    }
}

/// Re-runs the pod gesture (`desired: None`) for every project on the
/// default PHP version: a deposited default-version pod keeps serving its
/// old image until redeposited. The first failure is persisted in the
/// dashboard's reconciliation slot before surfacing, the mutation that
/// changed the default is already committed and the frontend hides any
/// same-value retry action, so the same-mode retry is the recovery path
/// (review of PR #63).
async fn reconcile_default_version_projects(state: &AppState) -> Result<()> {
    // The default change or removal is already committed: even the
    // enumeration failing must land in the slot, or the dashboard would
    // have no same-mode retry for pods left on the old image (review of
    // PR #63).
    let projects = match state.projects.service.list_projects().await {
        Ok(projects) => projects,
        Err(e) => {
            let failure: crate::error::AppError = e.into();
            state.record_startup_reconciliation_error(&failure).await;
            return Err(failure);
        }
    };
    let mut first_failure: Option<crate::error::AppError> = None;
    let mut any_applied = false;
    for project in projects {
        if !project.runtime.is_php()
            || project.php_version != crate::domain::projects::model::VERSION_DEFAULT
        {
            continue;
        }
        match crate::commands::services::mode::switch_project_target(
            state,
            &project.id,
            crate::domain::services::mode::manager::ProjectTarget::ContainerRecorded,
        )
        .await
        {
            Ok(crate::domain::services::mode::manager::ProjectSwitch::Applied) => {
                // Repaired: a pending gesture failure of this project is
                // resolved by the completed reconciliation (review of
                // PR #63).
                state.clear_project_reconciliation_error(&project.id).await;
                any_applied = true;
            }
            // NotDeposited (or a raced Native switch) deposited and started
            // nothing: a pending recovery signal survives (review of
            // PR #63).
            Ok(_) => {}
            Err(e) => {
                // A row deleted between the enumeration and the gesture is
                // a completed skip, like the watcher catch-up treats it:
                // nothing is pending for a project that no longer exists
                // (review of PR #63).
                if matches!(
                    state.projects.service.get_project(&project.id).await,
                    Err(crate::domain::projects::error::ProjectError::NotFound(_))
                ) {
                    continue;
                }
                log::error!(
                    "[PHP] Pod of '{}' not reconciled after the default change: {}",
                    project.name,
                    e
                );
                // Recorded under the affected project, like every other
                // per-project rollout failure: its own toggle, internal
                // retry or deletion clears it, the global slot is
                // reserved for the enumeration failure above (review of
                // PR #63).
                state
                    .record_project_reconciliation_error(&project.id, &e)
                    .await;
                first_failure.get_or_insert(e);
            }
        }
    }
    // One neutral completion event for the whole loop: an arbitration can
    // have flipped recorded copies with no pull involved, and the cached
    // per-project switch states must refetch, a FAILED gesture can have
    // deposited the new state before its service or proxy step broke, so
    // failures refresh too (review of PR #63).
    if any_applied || first_failure.is_some() {
        state.emitter.emit_serialized(
            crate::shared::constants::events::MODE_IMAGE_PULL_COMPLETE,
            &crate::shared::events::ImagePullComplete { batch: 0 },
        );
    }
    if let Some(failure) = first_failure {
        return Err(failure);
    }
    Ok(())
}

/// Starts PHP-FPM for a specific version.
#[tauri::command]
#[specta::specta]
pub async fn start_php_fpm(version: String, state: State<'_, AppState>) -> Result<()> {
    require_installed(&version)?;
    Ok(start_fpm_internal(&version, state.php.running_fpm.clone()).await?)
}

/// Stops PHP-FPM for a specific version.
#[tauri::command]
#[specta::specta]
pub async fn stop_php_fpm(version: String, state: State<'_, AppState>) -> Result<()> {
    Ok(stop_fpm_internal(&version, state.php.running_fpm.clone()).await?)
}

/// Stops all running PHP-FPM processes.
#[tauri::command]
#[specta::specta]
pub async fn stop_all_php_fpm(state: State<'_, AppState>) -> Result<()> {
    crate::domain::services::php::manager::stop_all_fpm_internal(state.php.running_fpm.clone())
        .await;
    Ok(())
}

/// Gets the status of PHP-FPM for a specific version.
#[tauri::command]
#[specta::specta]
pub async fn get_php_fpm_status(version: String, state: State<'_, AppState>) -> Result<FpmStatus> {
    let short = paths::version_short(&version);

    if !is_version_installed(&version) {
        return Ok(FpmStatus::NotInstalled);
    }
    let fpm_map = state.php.running_fpm.read().await;

    if fpm_map.contains_key(&short) {
        Ok(FpmStatus::Running)
    } else {
        Ok(FpmStatus::Stopped)
    }
}

/// Removes an installed PHP version.
#[tauri::command]
#[specta::specta]
pub async fn remove_php_version(version: String, state: State<'_, AppState>) -> Result<()> {
    remove_php_version_on(&state, version).await
}

/// The removal of a PHP version on the live application state.
pub(crate) async fn remove_php_version_on(state: &AppState, version: String) -> Result<()> {
    // Validation and removal run under the mode switch lock, like the
    // default change: removing the current default migrates it to the
    // greatest remaining installed version, and a container project on the
    // default needs that successor to carry a FrankenPHP image, validated
    // BEFORE the destructive removal, or that project would refuse its
    // resolution for good (review of PR #63).
    let mut deferred_failure: Option<crate::error::AppError> = None;
    // Raised only when the recovery of a half-committed removal (marker
    // rewrite, pinned-row reset) itself failed: a fully repaired removal
    // must not be tagged as unrepaired debt (review of PR #63).
    let mut mutation_unrepaired = false;
    // Set when the removal failed before it committed: the servers stopped
    // for it start again on their rows before the failure surfaces.
    let mut uncommitted_failure: Option<crate::error::AppError> = None;
    let (result, container_default, moved_servers) = 'removal: {
        // The native Octane servers on the removed version start again on
        // the version their project moves to, the default or its successor,
        // read under the locks, whose FrankenPHP is installed outside them:
        // a removal that would move a server to a FrankenPHP that cannot be
        // installed is refused before anything is removed, as a version
        // change is (ADR 0028).
        let (_line, _mode_guard) =
            crate::commands::services::native_octane::lock_line_with_frankenphp(
                state,
                crate::commands::services::native_octane::FrankenphpNeed::Removal(&version),
            )
            .await?;
        let moved_servers =
            crate::commands::services::native_octane::native_octane_on_version(state, &version)
                .await?;
        let container_default = state
            .projects
            .service
            .has_container_projects_on_default_php()
            .await?;
        let was_default =
            crate::domain::services::php::repository::get_default_php_version(&state.db).await?
                == version;
        if container_default
            && was_default
            && let Some(successor) = state.php.service.removal_successor(&version).await?
        {
            crate::domain::services::mode::images::require_frankenphp_image_for_default(
                &successor,
            )?;
        }
        // A server holds the `frankenphp` of its version and, under Windows,
        // the DLLs of its PHP, which Windows refuses to delete while they
        // are loaded: the servers on the removed version stop before it
        // goes, and start again once the locks are released.
        for project_id in &moved_servers {
            state.projects.native_octane.stop(project_id).await;
        }
        let result = match state
            .php
            .service
            .remove_version(&version, &state.caddy.running)
            .await
        {
            Ok(result) => Some(result),
            Err(failure) => {
                // The default migration can have committed to SQLite
                // before the marker (or native orchestration) failed:
                // detected by re-reading the persisted default, the
                // default-version pods are reconciled below anyway, then
                // the original failure surfaces; retrying the removal
                // could not repair them, the version being already
                // unregistered (review of PR #63).
                let committed = container_default
                    && was_default
                    && crate::domain::services::php::repository::get_default_php_version(&state.db)
                        .await
                        .is_ok_and(|current| current != version);
                if !committed {
                    uncommitted_failure = Some(failure.into());
                    break 'removal (None, container_default, moved_servers);
                }
                // The failure can also predate the row resets: projects
                // still pinned to the removed version would be filtered
                // out by the default-only reconciliation below while
                // pointing at an uninstalled version, completed here,
                // .tool-versions and events included (review of PR #63).
                let repo = crate::domain::projects::repository::SqliteProjectRepository::new(
                    state.db.clone(),
                );
                let mut recovery_failure: Option<String> = None;
                // The default MARKER can be the failed half: shell `php`
                // resolves through it (fadogen-shim reads php.default) and
                // would keep naming the removed version's deleted binaries.
                // Rewritten from the persisted successor before the
                // original failure surfaces (review of PR #63).
                match crate::domain::services::php::repository::get_default_php_version(&state.db)
                    .await
                {
                    Ok(successor) => {
                        if let Err(e) = crate::domain::services::core::markers::set_default(
                            crate::domain::services::php::model::SERVICE_ID,
                            &successor,
                        ) {
                            log::error!("[PHP] Default marker not repaired: {e}");
                            recovery_failure =
                                Some(format!("the default marker could not be rewritten: {e}"));
                        }
                    }
                    Err(e) => {
                        log::error!("[PHP] Persisted default unreadable for repair: {e}");
                        recovery_failure = Some(format!(
                            "the persisted default could not be read to repair the marker: {e}"
                        ));
                    }
                }
                match repo.get_native_projects_by_php_version(&version).await {
                    Ok(pinned) => {
                        let ids: Vec<String> = pinned.iter().map(|p| p.id.clone()).collect();
                        match repo
                            .reset_projects_tool_version(
                                crate::domain::services::php::model::SERVICE_ID,
                                &version,
                            )
                            .await
                        {
                            Ok(_) => {
                                let (updated, file_failures) =
                                    crate::domain::projects::versions_file::sync_tool_versions_for_projects(
                                        &state.db,
                                        ids,
                                        "PHP Remove",
                                    )
                                    .await;
                                for project in updated {
                                    state.emitter.emit_serialized(
                                        events::PROJECT_UPDATED,
                                        &typed_events::ProjectUpdated { project },
                                    );
                                }
                                // A stale file after the row committed:
                                // every later repair skips the
                                // already-default row, so the failure is
                                // chained into the recovery AND recorded
                                // as PhpRepair debt per project (review of
                                // PR #63).
                                if !file_failures.is_empty() {
                                    record_tool_version_file_failures(state, &file_failures).await;
                                    let detail = format!(
                                        "{} project(s) kept a stale .tool-versions: {}",
                                        file_failures.len(),
                                        file_failures[0].1
                                    );
                                    recovery_failure = Some(match recovery_failure.take() {
                                        Some(recovery) => format!("{recovery}; {detail}"),
                                        None => detail,
                                    });
                                }
                            }
                            Err(e) => {
                                // No retry of the REMOVAL can complete this
                                // reset (the version is unregistered): the
                                // failure is chained into the surfaced
                                // error and recorded under every pinned
                                // project, whose page-level version change
                                // is the practical repair (review of
                                // PR #63).
                                log::error!(
                                    "[PHP] Pinned rows not reset after the partial removal: {e}"
                                );
                                let reset_failure: crate::error::AppError =
                                    crate::domain::services::error::ServiceError::InitFailed(
                                        format!(
                                            "projects pinned to the removed version could not \
be reset: {e}"
                                        ),
                                    )
                                    .into();
                                for id in &ids {
                                    state
                                        .record_project_reconciliation_error(id, &reset_failure)
                                        .await;
                                }
                                recovery_failure = Some(reset_failure.to_string());
                            }
                        }
                    }
                    Err(e) => {
                        log::error!("[PHP] Pinned rows not listed after the partial removal: {e}");
                        recovery_failure = Some(format!(
                            "projects pinned to the removed version could not be listed: {e}"
                        ));
                    }
                }
                let failure: crate::error::AppError = failure.into();
                mutation_unrepaired = recovery_failure.is_some();
                deferred_failure = Some(match recovery_failure {
                    Some(recovery) => crate::domain::services::error::ServiceError::InitFailed(
                        format!("{failure}; {recovery}"),
                    )
                    .into(),
                    None => failure,
                });
                None
            }
        };
        (result, container_default, moved_servers)
    };
    if let Some(failure) = uncommitted_failure {
        crate::commands::services::native_octane::restart_projects_native_octane(
            state,
            &moved_servers,
        )
        .await;
        return Err(failure);
    }

    let reconcile = container_default
        && (deferred_failure.is_some()
            || result
                .as_ref()
                .is_some_and(|r| r.new_default.is_some() || !r.updated_projects.is_empty()));
    if let Some(result) = result {
        for project in result.updated_projects {
            state.emitter.emit_serialized(
                events::PROJECT_UPDATED,
                &typed_events::ProjectUpdated { project },
            );
        }
        // The rows are committed: only these entries remember the stale
        // `.tool-versions` files a later repair would otherwise never
        // revisit (review of PR #63).
        record_tool_version_file_failures(state, &result.tool_version_file_failures).await;
    }

    // A removed default migrates every default-version pod to the successor
    // image, and a project pinned to the removed version was reset to the
    // default: both keep serving the removed version's image until their
    // pod is redeposited (review of PR #63).
    if reconcile && let Err(e) = reconcile_default_version_projects(state).await {
        // Combined like the default change: the marker problem must not
        // hide behind the pod one (review of PR #63).
        deferred_failure = Some(match deferred_failure.take() {
            Some(original) => {
                crate::domain::services::error::ServiceError::InitFailed(format!("{original}; {e}"))
                    .into()
            }
            None => e,
        });
    }

    // The servers stopped for the removal start again on the version their
    // row names now: the default or its successor once the version is gone,
    // the same version when its files could not all be removed.
    crate::commands::services::native_octane::restart_projects_native_octane(state, &moved_servers)
        .await;

    match deferred_failure {
        Some(failure) => {
            // Durable, like the default change: the removal committed and
            // no retry of it can repair the marker or the pinned rows,
            // the slot keeps the failure visible past the mutation state,
            // tagged apart when the mutation itself stayed half-committed
            // so mode switches and image-ready retries cannot clear it
            // (review of PR #63).
            if mutation_unrepaired {
                state
                    .record_php_mutation_reconciliation_error(&failure)
                    .await;
            } else {
                // The FULL repair is rerun before any clear, like the
                // default change: a marker-only success must not clear a
                // debt naming still-pinned rows (review of PR #63).
                repair_php_default_state(state).await;
                state.record_startup_reconciliation_error(&failure).await;
            }
            Err(failure)
        }
        None => {
            repair_php_default_state(state).await;
            Ok(())
        }
    }
}

/// Gets the PHP configuration for a version.
#[tauri::command]
#[specta::specta]
pub async fn get_php_config(
    version: String,
) -> Result<crate::domain::services::php::model::PhpConfig> {
    require_installed(&version)?;
    Ok(crate::domain::services::php::config::parse_php_config(
        &version,
    )?)
}

/// Updates the PHP configuration and restarts PHP-FPM if running, then the
/// other processes on that version, which read it at their start.
#[tauri::command]
#[specta::specta]
pub async fn update_php_config(
    version: String,
    config: crate::domain::services::php::model::PhpConfig,
    state: State<'_, AppState>,
) -> Result<()> {
    require_installed(&version)?;
    state.php.service.update_config(&version, &config).await?;
    restart_on_version(&state, &version, "config change").await
}

/// Updates an installed PHP version, then starts again its PHP-FPM and the
/// other processes on that version, which keep the replaced runtime loaded
/// until their next start. On Windows the replaced files go once they have.
#[tauri::command]
#[specta::specta]
pub async fn update_php_version(version: String, state: State<'_, AppState>) -> Result<()> {
    state
        .php
        .service
        .update_version(&state.emitter, &version)
        .await?;
    let restarted = restart_on_version(&state, &version, "update").await;
    if let Err(e) =
        crate::domain::services::php::download::remove_replaced_version_trees(&version).await
    {
        log::warn!("[PHP] {e}");
    }
    restarted
}

/// Starts again every process that runs on the PHP of `version`: its
/// PHP-FPM when it runs, then the others. One that cannot start leaves the
/// others to start on the new PHP all the same, and its error is the one
/// reported.
pub(crate) async fn restart_on_version(
    state: &AppState,
    version: &str,
    reason: &str,
) -> Result<()> {
    let fpm = state
        .php
        .service
        .restart_fpm_if_running(version, reason)
        .await;
    let dependents = restart_version_dependents(state, version).await;
    fpm.map_err(Into::into).and(dependents)
}

/// Starts again what runs on the PHP of `version` besides its PHP-FPM: the
/// native Octane servers on it (ADR 0028), then Reverb when `version` is the
/// default.
async fn restart_version_dependents(state: &AppState, version: &str) -> Result<()> {
    crate::commands::services::native_octane::restart_version_native_octane(state, version).await;
    let default =
        crate::domain::services::php::repository::get_default_php_version(&state.db).await?;
    if paths::version_short(&default) != paths::version_short(version) {
        return Ok(());
    }
    // Reverb restarts under the mode lock, as the default switch does it.
    let _mode_guard = state.mode_switch_lock.lock().await;
    crate::domain::services::orchestration::restart_php_dependents(
        &state.emitter,
        &state.db,
        &state.reverb,
    )
    .await?;
    Ok(())
}

/// Opens the PHP config directory in the system file explorer.
#[tauri::command]
#[specta::specta]
pub async fn open_php_config_dir(version: String) -> Result<()> {
    require_installed(&version)?;
    let config_dir = crate::domain::services::php::config::get_config_dir_path(&version)?;

    if !config_dir.exists() {
        std::fs::create_dir_all(&config_dir).map_err(|e| {
            ServiceError::ConfigGeneration(format!("Failed to create config directory: {}", e))
        })?;
    }

    tauri_plugin_opener::open_path(config_dir, None::<&str>)
        .map_err(|e| ServiceError::ConfigGeneration(format!("Failed to open directory: {}", e)))?;

    Ok(())
}

/// Derives the PHP default marker (and the pinned project rows) back from
/// the persisted state at every launch: a relaunch after a half-committed
/// default change or removal loses the in-memory debt, while `php.default`
/// (read by the shell shim) can still name the old or removed binary and
/// rows can stay pinned to an uninstalled version. The database is the
/// truth, the marker is rewritten from it unconditionally (idempotent),
/// and rows pinned to a version no longer installed are reset to the
/// default; what still fails is reconstructed as the same debt the
/// original mutation recorded (review of PR #63).
pub(crate) async fn repair_php_default_state(state: &crate::AppState) {
    use crate::domain::projects::DevMode;
    use crate::domain::projects::model::VERSION_DEFAULT;
    use crate::domain::services::php::repository as php_repo;

    // Whether every half of the repair verifiably completed: only then may
    // the pending PhpMutation debt be cleared, a mutation rewriting the
    // marker alone says nothing about rows a broken removal left pinned
    // (review of PR #63).
    let mut sound = true;

    match php_repo::get_default_php_version(&state.db).await {
        Ok(version) => {
            if let Err(e) = crate::domain::services::core::markers::set_default(
                crate::domain::services::php::model::SERVICE_ID,
                &version,
            ) {
                sound = false;
                log::error!("[Startup] PHP default marker not rewritten: {e}");
                let failure: crate::error::AppError =
                    crate::domain::services::error::ServiceError::InitFailed(format!(
                        "the PHP default marker could not be rewritten from the persisted \
                         default: {e}"
                    ))
                    .into();
                state
                    .record_php_mutation_reconciliation_error(&failure)
                    .await;
            }
        }
        // The POSITIVELY identified fresh-install case: the default was
        // never registered (empty setting), nothing to derive the marker
        // from, the extraction path writes it. Only this absence stays
        // silent.
        Err(crate::domain::services::error::ServiceError::InvalidInput(detail)) => {
            log::info!("[Startup] PHP default not set yet, marker left as is: {detail}");
        }
        // A transiently unreadable default keeps the repair debt PENDING:
        // the previous process's slot died with it, and a stale marker
        // would otherwise steer the shell shim with no visible signal
        // until another relaunch (review of PR #63).
        Err(e) => {
            sound = false;
            log::warn!("[Startup] PHP default not read, marker left as is: {e}");
            let failure: crate::error::AppError =
                crate::domain::services::error::ServiceError::InitFailed(format!(
                    "the PHP default marker could not be verified: the persisted default \
                     could not be read: {e}"
                ))
                .into();
            state
                .record_php_mutation_reconciliation_error(&failure)
                .await;
        }
    }

    // A removal interrupted between its commit and the pinned-row reset
    // leaves rows on a version that is no longer installed: completed
    // here, per-project failures reconstructed for what still resists. An
    // unreadable input keeps the debt PENDING in the durable slot, a
    // silently skipped repair would report a clean startup while rows and
    // `.tool-versions` files still name the removed version (review of
    // PR #63).
    let installed = match php_repo::get_installed_php_versions(&state.db).await {
        Ok(versions) => versions,
        Err(e) => {
            log::warn!("[Startup] Installed PHP versions not read, pinned rows not checked: {e}");
            // `sound` never turns true again on this path: no clear runs.
            let failure: crate::error::AppError =
                crate::domain::services::error::ServiceError::InitFailed(format!(
                    "the pinned-row repair could not run: the installed PHP versions could \
                     not be read: {e}"
                ))
                .into();
            state
                .record_php_mutation_reconciliation_error(&failure)
                .await;
            return;
        }
    };
    let projects = match state.projects.service.list_projects().await {
        Ok(projects) => projects,
        Err(e) => {
            log::warn!("[Startup] Projects not listed, pinned rows not checked: {e}");
            let failure: crate::error::AppError =
                crate::domain::services::error::ServiceError::InitFailed(format!(
                    "the pinned-row repair could not run: the projects could not be listed: {e}"
                ))
                .into();
            state
                .record_php_mutation_reconciliation_error(&failure)
                .await;
            return;
        }
    };
    for project in projects {
        // A container project's version names the PHP line of its pod, not
        // a native install: nothing native is missing for it (ADR 0025).
        if project.mode != DevMode::Native
            || !project.runtime.is_php()
            || project.php_version == VERSION_DEFAULT
            || installed.contains(&project.php_version)
        {
            continue;
        }
        // `.tool-versions` is repaired BEFORE the row commits: committing
        // the row first would make every later launch skip this project
        // (already `default`) while the stale file keeps selecting the
        // removed version through the shell integration (review of
        // PR #63). A missing tree writes nothing and does not fail.
        // PhpRepair-scoped: only this repair completing (or the page's own
        // successful version change, or the deletion) clears it, a pod
        // gesture retries neither write (review of PR #63).
        if let Err(e) = crate::domain::projects::versions_file::write_tool_versions_file(
            std::path::Path::new(&project.path),
            VERSION_DEFAULT,
        ) {
            sound = false;
            let failure: crate::error::AppError =
                crate::domain::services::error::ServiceError::InitFailed(format!(
                    "the project stayed pinned to the uninstalled PHP {}: its .tool-versions \
                     could not be repaired: {e}",
                    project.php_version
                ))
                .into();
            state
                .record_project_error_scoped(
                    &project.id,
                    &failure,
                    crate::state::ProjectErrorScope::PhpRepair,
                )
                .await;
            continue;
        }
        match state
            .projects
            .service
            .update_project_php_version(&project.id, VERSION_DEFAULT)
            .await
        {
            Ok(_) => {
                log::info!(
                    "[Startup] Project '{}' reset to the default PHP version ({} is not installed)",
                    project.name,
                    project.php_version
                );
                state
                    .clear_project_error_scoped(
                        &project.id,
                        crate::state::ProjectErrorScope::PhpRepair,
                    )
                    .await;
            }
            Err(e) => {
                sound = false;
                let failure: crate::error::AppError =
                    crate::domain::services::error::ServiceError::InitFailed(format!(
                        "the project stayed pinned to the uninstalled PHP {}: {e}",
                        project.php_version
                    ))
                    .into();
                state
                    .record_project_error_scoped(
                        &project.id,
                        &failure,
                        crate::state::ProjectErrorScope::PhpRepair,
                    )
                    .await;
            }
        }
    }
    // Every half of the repair completed: the pending PhpMutation debt,
    // this launch's own records included, is verifiably repaid (review of
    // PR #63).
    if sound {
        state.clear_php_mutation_reconciliation_error().await;
    }
}
