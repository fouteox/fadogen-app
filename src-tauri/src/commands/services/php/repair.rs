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
        if project.server.is_compiled()
            || project.mode != DevMode::Native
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
