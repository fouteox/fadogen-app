use super::*;

/// [`set_project_octane`] on the application state.
pub(crate) async fn apply_project_octane(
    state: &AppState,
    id: &str,
    octane: bool,
) -> Result<Project> {
    use crate::domain::services::error::ServiceError;
    use crate::domain::services::mode::manager::ProjectSwitch;
    if octane {
        // Enabling without laravel/octane in the manifest would hand the
        // pod an octane:start that does not exist and restart-loop its PHP
        // member: refused before anything is persisted (review of PR #64).
        // The check reads composer.json best effort; unreadable refuses
        // conservatively. Disabling needs no package.
        let project = state.projects.service.get_project(id).await?;
        if !crate::domain::services::mode::octane::octane_dependency_declared(std::path::Path::new(
            &project.path,
        )) {
            return Err(ServiceError::InvalidInput(format!(
                "project {}: laravel/octane is not in composer.json; install it first \
                 (composer require laravel/octane, then php artisan octane:install)",
                project.name
            ))
            .into());
        }
    }
    // A rendering that failed is reported once the watcher below follows
    // the flag: the server runs, and its saves must reload it all the same.
    let mut render_failure: Option<crate::error::AppError> = None;
    {
        // The flag is saved under the mode lock, and the native server
        // follows it there: a switch of the project either completes first,
        // and the project is native below, or runs after and reads the flag.
        // A native project's FrankenPHP, of the version it runs on under
        // the lock, is installed outside it and before the flag is saved: a
        // slow download queues no gesture, and one that fails leaves Octane
        // off (ADR 0028).
        let _mode_guard = if octane {
            crate::commands::services::native_octane::lock_with_frankenphp(
                state,
                crate::commands::services::native_octane::FrankenphpNeed::Project(id),
            )
            .await?
        } else {
            state.mode_switch_lock.lock().await
        };
        // A native project leaving its Octane server is served by the
        // PHP-FPM of its version again: that FPM runs before the flag is
        // saved, and one that cannot start leaves Octane on, the project on
        // the server that serves it (ADR 0028).
        if !octane {
            let project = state.projects.service.get_project(id).await?;
            if crate::commands::services::native_octane::wants_native_octane(&project) {
                crate::commands::services::native_octane::ensure_fpm(state, &project).await?;
            }
        }
        state.projects.service.set_octane(id, octane).await?;
        // A native project is served by its own Octane server once the flag
        // is on, and by the PHP-FPM of its version again once it is off
        // (ADR 0028): the server starts before the Proxy local and a running
        // tunnel render the project to it, and stops once they render the
        // project to its FPM.
        if state.projects.service.get_project(id).await?.mode == DevMode::Native {
            let started = if octane {
                crate::commands::services::native_octane::reconcile_native_octane(state, id).await
            } else {
                Ok(())
            };
            // A server that did not start leaves the flag off and the
            // project on the PHP-FPM routes it was served by: nothing is
            // rendered to a port nothing serves, and the gesture's error
            // says why. Nothing is left to record under the project.
            if let Err(failure) = started {
                state.projects.service.set_octane(id, false).await?;
                crate::commands::services::native_octane::reconcile_native_octane(state, id)
                    .await?;
                return Err(failure.into());
            }
            // Read again: a first start allocated the ports both render to.
            let project = state.projects.service.get_project(id).await?;
            let proxied =
                reconcile_project_caddyfile(&state.db, id, state.caddy.running.clone()).await;
            let tunneled = crate::commands::services::cloudflared::refresh_project_tunnel(
                &state.db,
                &state.tunnels,
                &project,
            )
            .await;
            // A server is stopped only once nothing routes to it any more:
            // a failed rendering leaves it serving the old routes.
            if !octane && proxied.is_ok() && tunneled.is_ok() {
                crate::commands::services::native_octane::reconcile_native_octane(state, id)
                    .await?;
            }
            render_failure = proxied
                .map_err(crate::error::AppError::from)
                .and(tunneled)
                .err();
        }
    }
    match crate::commands::services::mode::switch_project_target(
        state,
        id,
        crate::domain::services::mode::manager::ProjectTarget::ContainerRecorded,
    )
    .await
    {
        // The redeposit ran: like the interrupteur, a completed gesture
        // resolves THIS project's pending failure (review of PR #63).
        Ok(ProjectSwitch::Applied) => {
            state.clear_project_reconciliation_error(id).await;
        }
        // Nothing to drive: the flag is saved, the next deposit applies it.
        Ok(ProjectSwitch::NotInContainerMode | ProjectSwitch::NotDeposited) => {}
        // A newer gesture completed meanwhile: the freshest state stands.
        Err(failure @ crate::error::AppError::Service(ServiceError::GestureSuperseded)) => {
            return Err(failure);
        }
        Err(failure) => {
            // The flag IS persisted but the pod still runs the previous
            // command: recorded under the project, like a failed toggle.
            state
                .record_project_reconciliation_error(id, &failure)
                .await;
            return Err(failure);
        }
    }
    if let Some(failure) = render_failure {
        return Err(failure);
    }
    Ok(state.projects.service.get_project(id).await?)
}
