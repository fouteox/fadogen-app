use super::*;

use super::watchers::reconcile_octane_watcher;
/// Propagates a shared native service's port move to the Container-mode
/// projects: the pods whose PHP member pins an address resolved from that
/// service are redeposited and restarted, the only gesture that recreates a
/// container and so the only one that propagates a pinned variable
/// (issue #138). A service no pod follows costs nothing.
///
/// Best effort: a project whose gesture fails records its own banner, and
/// the next launch reconciles whatever is left, the reconciliation there
/// compares the same rendering.
pub(crate) async fn propagate_shared_service_port(state: &AppState, service: ServiceId) {
    let Some(follows) = projects::pods_following(service) else {
        return;
    };
    let unit_paths = match app_unit_paths() {
        Ok(paths) => paths,
        Err(e) => {
            log::error!("[Mode] Unit paths unavailable, pods not redeposited: {e}");
            return;
        }
    };
    // Only the already-deposited projects: a never-deposited one has no
    // desired state to reconcile, and a launch never births one either
    // (ADR 0017).
    let pods = match projects::resolve_project_pods(
        &state.db,
        &unit_paths.reference_dir,
        &unit_paths.php_settings_root,
    )
    .await
    {
        Ok(pods) => pods,
        Err(e) => {
            log::error!("[Mode] Pods not resolved after {service:?} moved its port: {e}");
            return;
        }
    };
    for pod in pods.pods.iter().filter(|pod| follows(pod)) {
        if let Err(e) =
            switch_project_target(state, &pod.project_id, ProjectTarget::ContainerRecorded).await
        {
            log::error!(
                "[Mode] Project {} not redeposited after {service:?} moved its port: {e}",
                pod.slug
            );
        }
    }
}

/// The per-project switch on a plain state reference, shared with the
/// creation flow: a project created through Fadogen in Container mode is
/// born switched on and deposits its Units at creation (ADR 0017).
pub(crate) async fn switch_project_target(
    state: &AppState,
    project_id: &str,
    target: ProjectTarget,
) -> Result<ProjectSwitch> {
    let steps = AppProjectSwitchSteps {
        state,
        project_id,
        entered: false,
    };
    switch_with(steps, target).await
}

/// The same switch for a caller already past the project's gate.
pub(super) async fn switch_entered_project(
    state: &AppState,
    project_id: &str,
    target: ProjectTarget,
) -> Result<ProjectSwitch> {
    let steps = AppProjectSwitchSteps {
        state,
        project_id,
        entered: true,
    };
    switch_with(steps, target).await
}

async fn switch_with(
    mut steps: AppProjectSwitchSteps<'_>,
    target: ProjectTarget,
) -> Result<ProjectSwitch> {
    let AppProjectSwitchSteps {
        state, project_id, ..
    } = steps;
    let switched = switch_project(
        &ModeHandles {
            podman: &state.podman,
            unit_paths: &app_unit_paths()?,
            pool: &state.db,
            emitter: &state.emitter,
            mode_switch_lock: &state.mode_switch_lock,
            platform: Platform::current(),
        },
        project_id,
        target,
        &mut steps,
    )
    .await;
    // The Octane watcher follows the state the gesture settled, including
    // a partial failure that flipped the recorded state before breaking:
    // reconciled from the actual recorded state either way (ADR 0018).
    let watcher = reconcile_octane_watcher(state, project_id).await;
    // So does the terminal of the project: the shim runs its PHP in the pod
    // exactly while the recorded mode is Container.
    state.projects.service.rewrite_project_index().await;
    let switched = switched?;
    // The gesture itself settled, but a watcher that should run could not
    // start: surfaced like any post-deposit failure, so the caller records
    // a retryable error instead of promising save-triggered reloads with
    // no watcher running (review of PR #64).
    watcher?;
    Ok(switched)
}

/// The project switch steps driven on the live application state.
struct AppProjectSwitchSteps<'a> {
    state: &'a AppState,
    project_id: &'a str,
    /// Whether the caller holds the project's gate for the whole gesture.
    entered: bool,
}

impl ProjectSwitchSteps for AppProjectSwitchSteps<'_> {
    async fn enter_project(&mut self) -> Option<tokio::sync::OwnedMutexGuard<()>> {
        if self.entered {
            return None;
        }
        Some(self.state.projects.gates.enter(self.project_id).await)
    }

    async fn ensure_container_runtime(&mut self) -> ServiceResult<()> {
        let state = self.state;
        // The Engine first: an unavailable one refuses the gesture before
        // anything is created.
        crate::domain::services::mode::engine::detect(&state.podman, Platform::current())
            .await
            .require_available()?;
        // Then the default Machine, created when absent, started when
        // stopped, reused otherwise, with the boot token written before
        // any boot is driven (issue #67).
        let unit_paths = paths::units_reference_dir().map_err(|e| {
            crate::domain::services::error::ServiceError::InitFailed(format!(
                "the app unit directories are unavailable: {e}"
            ))
        })?;
        crate::domain::services::mode::machine::reconcile_for_switch(
            &state.podman,
            &state.emitter,
            Some(&unit_paths),
        )
        .await?;
        // Last, the linger of a host that runs the Engine itself, turned on
        // when it is missing. A refusal never refuses the gesture: it stays
        // on the mode status as a warning.
        state.refresh_linger_warning().await;
        // And the system target every pod waits on, only read: an inactive
        // one delays the pods without refusing anything either.
        state.refresh_network_online_warning().await;
        // And the networking mode of a WSL Machine that was there before the
        // app, only read too: the gesture that changes it stops the Machine.
        state.refresh_user_mode_networking_warning().await;
        // And the transport of the Windows drives, read in the Machine the
        // reconciliation above left running: the gesture that changes it
        // stops every WSL distribution.
        state.refresh_drive_transport_warning().await;
        Ok(())
    }

    async fn probe_project_write(&mut self, pod: &ProjectPod) -> ServiceResult<()> {
        // The platform `ProjectPod::spec` builds the member for: the probe
        // and the member name the project tree from the same value.
        probe::probe_project_write(
            &self.state.podman,
            Platform::current(),
            &pod.path,
            &pod.image,
        )
        .await
    }

    async fn stop_project_tunnel(&mut self) {
        // Its Caddyfile goes with it: the shared `projects/*` import would
        // keep serving a php_fastcgi block for a project now running in a
        // pod. Best effort, a tunnel that will not die surfaces nowhere
        // useful, and the project's own file is rewritten right after.
        let state = self.state;
        match state.projects.service.get_project(self.project_id).await {
            Ok(project) => {
                crate::commands::services::cloudflared::teardown_project_tunnel(state, &project)
                    .await;
            }
            Err(e) => log::warn!(
                "[Mode] Project {} unreadable, its tunnel is left alone: {e}",
                self.project_id
            ),
        }
    }

    async fn stop_native_octane(&mut self) {
        self.state.projects.processes.stop(self.project_id, None);
        match self
            .state
            .projects
            .service
            .get_project(self.project_id)
            .await
        {
            Ok(project) => {
                crate::commands::services::native_octane::stop_native_octane(self.state, &project)
                    .await;
            }
            // Without its row, the server of this launch stops all the same.
            Err(e) => {
                log::warn!("[Octane] Project not read, its ports left as they are: {e}");
                self.state
                    .projects
                    .native_octane
                    .stop(self.project_id)
                    .await;
            }
        }
    }

    async fn start_native_octane(&mut self) -> ServiceResult<()> {
        // A FrankenPHP the preflight did not install, Octane turned on after
        // it read the flag, is not downloaded under the mode lock: the
        // project is served by its PHP-FPM, and its server starts once the
        // switch is done (ADR 0028).
        if let Ok(project) = self
            .state
            .projects
            .service
            .get_project(self.project_id)
            .await
            && !crate::commands::services::native_octane::frankenphp_ready(self.state, &project)
                .await
        {
            crate::commands::services::native_octane::fall_back_to_fpm(self.state, &project).await;
            return Ok(());
        }
        let Err(failure) = crate::commands::services::native_octane::reconcile_native_octane(
            self.state,
            self.project_id,
        )
        .await
        else {
            return Ok(());
        };
        // As a failed Octane gesture does: the flag goes off, and the
        // project stays on the PHP-FPM this switch started for it.
        if let Err(e) = self
            .state
            .projects
            .service
            .set_octane(self.project_id, false)
            .await
        {
            return Err(ServiceError::InitFailed(format!(
                "{failure}; Octane could not be turned off: {e}"
            )));
        }
        if let Err(e) = crate::commands::services::native_octane::reconcile_native_octane(
            self.state,
            self.project_id,
        )
        .await
        {
            log::warn!("[Octane] The server that did not start was not cleared: {e}");
        }
        Err(failure)
    }

    async fn ensure_project_fpm(&mut self, php_version: &str) -> ServiceResult<()> {
        php::start_fpm_internal(php_version, self.state.php.running_fpm.clone()).await
    }

    async fn apply_project_proxy(&mut self) -> ServiceResult<()> {
        caddy::reconcile_and_reload_project(
            &self.state.db,
            self.project_id,
            self.state.caddy.running.clone(),
        )
        .await
    }

    async fn native_builds(&mut self, asked: SharedUse) -> NativeBuilds {
        native_builds_or_served(self.state, asked).await
    }

    async fn orphan_sweep_completed(&mut self) {
        // The global sweep succeeded: any pending Cleanup-owned failure is
        // resolved by it, Startup failures are unrelated and stay (review
        // of PR #63).
        let mut slot = self.state.startup_reconciliation_error.write().await;
        if matches!(
            slot.as_ref(),
            Some(e) if e.source == crate::state::ReconciliationErrorSource::Cleanup
        ) {
            *slot = None;
        }
    }
}
