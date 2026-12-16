//! Service auto-start orchestration.
//!
//! Starts the local services when the app launches. The native services,
//! the Proxy local, PHP-FPM, Mailpit, the singletons and the datastore
//! services, run in either mode (ADR 0025); the Container mode adds the
//! reconciliation of the project pods in the Machine.

use crate::AppState;
use crate::domain::projects::DevMode;
use crate::domain::services::error::ServiceError;
use crate::domain::services::mode::boot::BootGesture;
use crate::domain::services::php::repository as php_repo;
use crate::domain::services::{caddy, datastore, garage, mailpit, mode, php, reverb, typesense};
use crate::error::AppError;
use crate::infra::podman::PodmanPort;
use crate::shared::event_emitter::EventEmitter;
use log::{error, info};
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use tokio::sync::RwLock;

mod tasks;

/// Chains a later failure into the rollout accumulator instead of
/// dropping it: the first failure stays first, the new one is appended so
/// nothing surfaced disappears (review of PR #63).
fn chain_failure(slot: &mut Option<ServiceError>, failure: ServiceError) {
    *slot = Some(match slot.take() {
        Some(original) => ServiceError::InitFailed(format!("{original}; {failure}")),
        None => failure,
    });
}

/// Handles a startup error for a service: logs "already running" as info,
/// or logs the error and stores it as serialized JSON for frontend display.
async fn handle_startup_error(
    service_name: &str,
    error: ServiceError,
    startup_error: &RwLock<Option<serde_json::Value>>,
) {
    if error.is_already_running() {
        info!(
            "[Startup] {} already running, no action needed",
            service_name
        );
    } else {
        error!("[Startup] {} start failed: {}", service_name, error);
        let app_error: AppError = error.into();
        *startup_error.write().await = serde_json::to_value(&app_error).ok();
    }
}

/// Starts services based on the current mode on application launch.
///
/// Errors are logged but don't crash the application.
pub async fn auto_start_services(state: &AppState) {
    #[cfg(unix)]
    if let Err(error) = state.projects.processes.session().await {
        log::warn!("Could not recover project processes: {error}");
    }
    // A relaunch after a half-committed PHP default change or removal
    // lost the in-memory debt: the marker and the pinned rows are derived
    // back from the persisted state, in every mode, before anything
    // resolves a PHP version (review of PR #63).
    crate::commands::services::php::repair_php_default_state(state).await;

    // Only generate cert files (no trust store installation, no user dialog).
    // Trust store installation is handled by the frontend PKI setup dialog.
    if let Err(e) = caddy::pki::ensure_certs_generated() {
        error!("[Startup] PKI cert generation failed: {}", e);
    }

    // Add Fadogen CA and SSL config to cacert.pem (base cacert.pem extracted in Phase 1)
    if let Err(e) = php::cacert::ensure_fadogen_ca_in_cacert() {
        error!("[Startup] Failed to add Fadogen CA to cacert.pem: {}", e);
    }
    if let Err(e) = php::cacert::update_existing_php_ini_ssl() {
        error!("[Startup] Failed to update php.ini SSL config: {}", e);
    }

    info!("[Startup] Starting native services...");
    {
        // The Proxy local renders every project in its own mode, so it
        // starts under the lock: a gesture racing this launch must not
        // leave it on the losing rendering. The other natives read no
        // project at all and start outside, where a slow datastore
        // readiness cannot queue a user's gesture behind it.
        let _mode_guard = state.mode_switch_lock.lock().await;
        // A tunnel Caddyfile can survive a kill of the app, and the shared
        // projects/* import would serve its php_fastcgi block for a project
        // that now runs in a pod (ADR 0025). Only the container projects'
        // files are swept: a native project's tunnel file is stale but
        // harmless, and nothing else remembers it.
        sweep_container_tunnel_caddyfiles(state).await;
        start_caddy_services(state.emitter.clone(), &state.db, &state.caddy).await;
    }
    // Every native runs whatever the projects' modes are (ADR 0025): none of
    // them stops for a mode, so the launch starts the same local stack every
    // time. The proxy above is already up; its start here is the guarded
    // no-op of a running Caddy.
    start_native_services(state).await;

    // A native project with Octane on is served by its own server, which
    // runs on the natives above (ADR 0028). Each start holds the mode lock,
    // so that no gesture moves its project into a pod meanwhile.
    crate::commands::services::native_octane::start_all_native_octane(state).await;

    // The Machine is only touched when a project actually runs in it: an app
    // with no container project never boots a VM (ADR 0025).
    reconcile_container_workloads(state, ReconcileDriver::Startup).await;

    info!("[Startup] Auto-start complete");
}

/// Removes the tunnel Caddyfile of every CONTAINER project: its php_fastcgi
/// block would be imported beside the project's own `reverse_proxy` one and
/// serve the project's hostname from a PHP-FPM that does not run it
/// (ADR 0025). An unreadable listing sweeps nothing, the next gesture on
/// the project rewrites its files anyway.
async fn sweep_container_tunnel_caddyfiles(state: &AppState) {
    let projects = match state.projects.service.list_projects().await {
        Ok(projects) => projects,
        Err(e) => {
            log::warn!("[Startup] Projects not listed, the tunnel Caddyfiles stay: {e}");
            return;
        }
    };
    for project in projects.iter().filter(|p| p.mode == DevMode::Container) {
        if let Err(e) = caddy::remove_tunnel_caddyfile(project) {
            log::warn!(
                "[Startup] Tunnel Caddyfile of {} not removed: {e}",
                project.name
            );
        }
    }
}

/// Starts native mode services (Caddy, PHP-FPM, Mailpit, Reverb, Garage, Typesense, Datastore).
pub async fn start_native_services(state: &AppState) {
    let emitter = &state.emitter;

    // Start Caddy, PHP-FPM, Mailpit, Reverb, Garage, Typesense, and Datastore in parallel (independent)
    let caddy_handle = {
        let emitter = emitter.clone();
        let pool = state.db.clone();
        let caddy = state.caddy.clone();
        tokio::spawn(async move { start_caddy_services(emitter, &pool, &caddy).await })
    };

    let php_handle = {
        let pool = state.db.clone();
        let running_fpm = state.php.running_fpm.clone();
        tokio::spawn(async move { start_php_fpm(&pool, running_fpm).await })
    };

    let mailpit_handle = {
        let emitter = emitter.clone();
        let running_mailpit = state.mailpit.running.clone();
        let mailpit_startup_error = state.mailpit.startup_error.clone();
        let mailpit_logs = state.mailpit.logs.clone();
        tokio::spawn(async move {
            start_mailpit_service(
                emitter,
                running_mailpit,
                mailpit_startup_error,
                mailpit_logs,
            )
            .await
        })
    };

    let reverb_handle = {
        let emitter = emitter.clone();
        let pool = state.db.clone();
        let reverb = state.reverb.clone();
        tokio::spawn(async move { start_reverb_service(emitter, &pool, &reverb).await })
    };

    let garage_handle = {
        let emitter = emitter.clone();
        let pool = state.db.clone();
        let garage = state.garage.clone();
        tokio::spawn(async move { start_garage_service(emitter, &pool, &garage).await })
    };

    let typesense_handle = {
        let emitter = emitter.clone();
        let pool = state.db.clone();
        let typesense = state.typesense.clone();
        tokio::spawn(async move { start_typesense_service(emitter, &pool, &typesense).await })
    };

    let datastore_handle = {
        let emitter = emitter.clone();
        let pool = state.db.clone();
        let running_services = state.datastore.running_services.clone();
        let service_logs = state.datastore.service_logs.clone();
        let startup_errors = state.datastore.startup_errors.clone();
        tokio::spawn(async move {
            start_datastore_services(
                &emitter,
                &pool,
                running_services,
                service_logs,
                startup_errors,
            )
            .await
        })
    };

    tasks::join_startup_tasks(
        [
            ("Caddy", caddy_handle),
            ("PHP-FPM", php_handle),
            ("Mailpit", mailpit_handle),
            ("Reverb", reverb_handle),
            ("Garage", garage_handle),
            ("Typesense", typesense_handle),
            ("Datastore", datastore_handle),
        ],
        |name, error| error!("[Startup] {name} task failed: {error}"),
    )
    .await;

    // Add Caddy's intermediate CA to cacert.pem (Caddy generates it on first start)
    // PHP reads cacert.pem on each cURL request, so this works even though PHP-FPM is already running
    if let Err(e) = php::cacert::ensure_caddy_intermediate_in_cacert() {
        error!("[Startup] Failed to add Caddy intermediate CA: {}", e);
    }
}

/// Reconciles the container workloads of a Container-mode launch: the
/// Machine, the deposited Units and the project pods. It runs after the
/// natives, which serve the CA, the shared services and the fallback page
/// in either mode: a slow or offline registry must not keep every local
/// HTTPS domain down for minutes. An unavailable Engine is logged and shown
/// by the mode status.
/// Who is driving the container reconciliation.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReconcileDriver {
    /// The app launch. A standing inventory-unread token is a pending
    /// failure it cannot repair on its own: it publishes it and asks for the
    /// user's gesture.
    Startup,
    /// The user's "Reconcile the containers" action: the very gesture that
    /// token asks for. It reads the token as nothing and consumes both
    /// durable Machine tokens when the pass settles without a failure, it
    /// replaces the global switch, which was the only gesture that cleared
    /// `inventory_unread` (ADR 0025).
    Gesture,
}

/// Reconciles the container workloads: the Machine, the deposited Units and
/// the pods of every Container-mode project. Returns the first failure the
/// pass could not repair, `None` when it settled cleanly.
pub(crate) async fn reconcile_container_workloads(
    state: &AppState,
    driver: ReconcileDriver,
) -> Option<ServiceError> {
    // No container project, nothing in the Machine to reconcile, and the
    // Machine is not even looked at: an app that owns no pod never boots a
    // VM (ADR 0025).
    match state.projects.service.has_container_projects().await {
        Ok(false) => return None,
        Ok(true) => {}
        Err(e) => {
            error!("[Startup] Container projects not listed: {e}");
            return Some(ServiceError::InitFailed(format!(
                "the projects could not be listed: {e}"
            )));
        }
    }
    info!("[Startup] Reconciling the container workloads...");
    // A stopped Machine is started, an absent one is NOT created (creation
    // only happens on an explicit gesture): the error is logged here and the
    // dashboard shows it through the machine state of the mode status. On a
    // ready Machine the Units are re-deposited (idempotent, covers a
    // recreated VM) and standalone containers are started, a no-op when
    // already running.
    if let Err(e) = mode::engine::detect(&state.podman, mode::Platform::current())
        .await
        .require_available()
    {
        error!("[Startup] Container mode unavailable: {e}");
        return Some(e);
    }
    // The linger of a host that runs the Engine itself is read again at
    // every pass, which only gets here with a container project: the user
    // can turn it off behind the app, and the warning follows what is read.
    state.refresh_linger_warning().await;
    // So is the system target every pod waits on: what pulls it in can come
    // and go between two launches.
    state.refresh_network_online_warning().await;
    // So is the networking mode of a WSL Machine: the user can change it
    // behind the app, and a Machine can be recreated between two launches.
    state.refresh_user_mode_networking_warning().await;
    // The machine-boot token is read BEFORE the Machine is driven: written
    // by any launch or switch that booted (or waited on) the Machine and
    // consumed only after the owed pod boot gestures ran, it is the only
    // trace of a process killed inside that window, which spans the whole
    // image pre-pull. Without it the next launch sees a running Machine
    // (machine_booted false), a complete listing and current applied
    // markers: no gesture is replanned and a pod that missed its boot stays
    // down for good (issue #67). Unresolvable unit paths skip the token
    // layer; the boot proceeds unprotected and the rollout below reports
    // the same path failure anyway. A host without a Machine owes nothing:
    // nothing is read, listed or started there.
    let unit_paths = crate::commands::services::mode::app_unit_paths();
    let machine_booted = match mode::machine::boot_owed_at_startup(
        &state.podman,
        &state.emitter,
        unit_paths
            .as_ref()
            .ok()
            .map(|paths| paths.reference_dir.as_path()),
    )
    .await
    {
        Ok(owed) => owed,
        Err(e) => {
            error!("[Startup] Machine not ready: {e}");
            return Some(e);
        }
    };
    // The transport of the Windows drives is read once the Machine runs,
    // which `findmnt` needs: the user can change it behind the app between
    // two launches.
    state.refresh_drive_transport_warning().await;
    {
        // Best-effort early exit, deliberately without the lock: the last
        // container project went Native while the Machine was booting, and
        // resolving then pulling images would download for nothing. An
        // unreadable listing skips too, no mutation happens on uncertain
        // data, the next pass retries. The races a snapshot cannot see are
        // handled below: every mutation runs under the lock with the
        // listing re-read.
        if !state
            .projects
            .service
            .has_container_projects()
            .await
            .unwrap_or(false)
        {
            info!("[Startup] No container project left after the Machine boot, nothing to deposit");
            return None;
        }
        match unit_paths {
            Ok(unit_paths) => {
                // The project pods are redeposited too (a pod is never
                // started at deposit: systemd alone brings the enabled ones
                // back at Machine boot, ADR 0017). This first resolution
                // only feeds the image batch: the authoritative snapshot is
                // re-resolved under the lock after the pull, and a failure
                // THERE is persisted, a persistently failing resolution
                // can never hide behind a successful static pull (review of
                // PR #63).
                // The generation baseline is captured BEFORE the snapshot
                // below is resolved: only a completed full switch bumps it
                // (images_ready), superseding this pull's failure, a
                // baseline read later would adopt the bumped value and let
                // the stale snapshot pass the equality check (review of
                // PR #63). Per-project mutations bump nothing: a pull
                // failure made obsolete by one is filtered by the fresh
                // re-check in the failure arm instead.
                let generation = state
                    .image_pull_generation
                    .load(std::sync::atomic::Ordering::Relaxed);
                let mut units = mode::units::delivered_units();
                let mut resolved: Vec<mode::projects::ProjectPod> = Vec::new();
                match mode::projects::resolve_project_pods(
                    &state.db,
                    &unit_paths.reference_dir,
                    &unit_paths.php_settings_root,
                )
                .await
                {
                    Ok(pods) => {
                        // A project whose own spec refuses, a PHP version
                        // with no FrankenPHP image, an unreadable .env, is
                        // refused ALONE: its failure lands under it, and
                        // every other pod is pulled and driven (ADR 0025).
                        record_refusals(state, &pods.refused).await;
                        units.extend(pods.pods.iter().flat_map(mode::projects::ProjectPod::units));
                        resolved = pods.pods;
                    }
                    Err(e) => error!("[Startup] Project pods not resolved for the pre-pull: {e}"),
                }
                let prepull_needing = mode::projects::pods_needing_reconciliation(
                    &resolved,
                    &unit_paths.reference_dir,
                );
                // First snapshot of the reconciliation candidates, BEFORE
                // the pre-pull, feeding ONLY the image batch: the restart
                // below also recycles a disabled pod that is still active
                // (started manually), so its images must be in the batch,
                // or its restart would fall back on the very implicit
                // `Pull=missing` the pre-pull exists to avoid (review of
                // PR #62). The gesture and the marker are decided on a
                // fresh observation after the deposit: an enabled pod can
                // finish its systemd cold boot on the old definition while
                // the potentially long pre-pull runs, and this snapshot
                // alone would then skip its restart yet advance its marker.
                let prepull_restarting: std::collections::HashSet<String> =
                    if prepull_needing.is_empty() {
                        std::collections::HashSet::new()
                    } else {
                        let pod_units: Vec<_> = prepull_needing
                            .iter()
                            .map(|pod| mode::projects::ProjectPod::pod_unit(pod))
                            .collect();
                        match mode::units::observe_unit_states(&state.podman, &pod_units).await {
                            Ok(states) => prepull_needing
                                .iter()
                                .zip(&states)
                                .filter(|(pod, state)| pod_needs_restart(pod, state))
                                .map(|(pod, _)| pod.slug.clone())
                                .collect(),
                            Err(e) => {
                                // Unobservable: the fresh observation after
                                // the deposit can recover and restart any of
                                // them, so every candidate's images are
                                // pulled conservatively.
                                error!("[Startup] Pods not observed before the pre-pull: {e}");
                                prepull_needing.iter().map(|pod| pod.slug.clone()).collect()
                            }
                        }
                    };
                // The images of everything about to run, the static
                // catalog, the switched-on pods and the pods about to be
                // restarted, are made present explicitly, with progress,
                // before the deposit: neither the standalone starts nor the
                // reconciliation restart below may pull hundreds of
                // megabytes implicitly, in silence (ADR 0015).
                let mut running_units = mode::units::delivered_units();
                running_units.extend(
                    resolved
                        .iter()
                        .filter(|pod| pod.enabled || prepull_restarting.contains(&pod.slug))
                        .flat_map(mode::projects::ProjectPod::units),
                );
                let images = mode::images::pinned_images(&running_units);
                let prepull_ok = match mode::images::ensure_images_present(
                    &state.podman,
                    &images,
                    &state.emitter,
                )
                .await
                {
                    Ok(()) => {
                        // The PHP mutation debt lives in its own slot: this
                        // purge only resolves a pending pull failure
                        // (review of PR #63).
                        *state.startup_reconciliation_error.write().await = None;
                        true
                    }
                    Err(e) => {
                        error!("[Startup] Images not pre-pulled: {e}");
                        // The deferred startup has no caller to surface the
                        // failure to: it is recorded for the polled mode
                        // status, so the dashboard can say the release
                        // reconciliation was skipped instead of showing the
                        // old containers as healthy. Unless a newer switch
                        // reconciled while this pull ran: its success
                        // supersedes this failure. The generation is
                        // rechecked under the error lock, images_ready
                        // bumps and clears under the same lock, so the
                        // check and the publication are one operation and a
                        // switch completing in between cannot be overwritten.
                        // A per-project mutation completing while the pull
                        // was in flight, a toggle pulling the image
                        // itself, a deletion sweeping the pod, bumps no
                        // generation, yet can have made this failure
                        // obsolete: the fresh snapshot is re-checked, and
                        // only an image still genuinely missing persists
                        // the failure. An unreadable re-check persists
                        // conservatively (review of PR #63).
                        let still_missing = match mode::projects::resolve_project_pods(
                            &state.db,
                            &unit_paths.reference_dir,
                            &unit_paths.php_settings_root,
                        )
                        .await
                        {
                            Ok(fresh) => {
                                let mut needed = mode::units::delivered_units();
                                // Only workloads this launch can actually
                                // restart gate the images: enabled pods and
                                // the disabled ones observed active before
                                // the pull. An inactive switched-off pod
                                // merely needing its marker would otherwise
                                // leave the WHOLE rollout pending on an
                                // absent image nothing starts, on every
                                // launch (review of PR #63).
                                needed.extend(
                                    fresh
                                        .pods
                                        .iter()
                                        .filter(|pod| {
                                            pod.enabled || prepull_restarting.contains(&pod.slug)
                                        })
                                        .flat_map(mode::projects::ProjectPod::units),
                                );
                                mode::images::missing_images(
                                    &state.podman,
                                    &mode::images::pinned_images(&needed),
                                )
                                .await
                                .map_or(true, |missing| !missing.is_empty())
                            }
                            Err(_) => true,
                        };
                        let mut stored = state.startup_reconciliation_error.write().await;
                        let superseded_by_switch = state
                            .image_pull_generation
                            .load(std::sync::atomic::Ordering::Relaxed)
                            != generation;
                        if superseded_by_switch {
                            info!("[Startup] Pull failure superseded by a completed switch");
                        } else if !still_missing {
                            // A concurrent mutation made the failed image
                            // moot, but only for the PULL: the rollout
                            // below still has deposits and gestures to run
                            // for every other project, so it PROCEEDS as if
                            // the pull had succeeded instead of silently
                            // skipping the whole reconciliation with no
                            // pending error (review of PR #63).
                            info!(
                                "[Startup] Pull failure superseded by a completed project \
mutation; the rollout proceeds"
                            );
                            *stored = None;
                        } else {
                            let app_error: crate::error::AppError = e.into();
                            *stored = crate::state::ReconciliationError::startup(&app_error);
                        }
                        drop(stored);
                        !superseded_by_switch && !still_missing
                    }
                };
                // The domain closed the batch BEFORE this branch stored (or
                // cleared) the error: the frontend refreshes the mode
                // status on that completion event, and its refetch can race
                // the write above and read the previous value. Re-published
                // now that the state landed, the extra event only costs a
                // second refetch.
                state.emitter.emit_serialized(
                    crate::shared::constants::events::MODE_IMAGE_PULL_COMPLETE,
                    // Batch 0, the neutral sentinel: this re-publication
                    // refreshes the listeners without claiming, or
                    // clearing, any live batch's progress display.
                    &crate::shared::events::ImagePullComplete { batch: 0 },
                );
                // Nothing mutates past a failed pre-pull: depositing the
                // new definitions and reloading would hand systemd, at the
                // next Machine boot, Units whose images the explicit
                // pre-pull could not fetch, the implicit `Pull=missing`
                // would retry the unavailable registry in silence and may
                // leave the pods failed (review of PR #62). The previous
                // remote state, definitions and stale members alike,
                // stays bootable as a whole; markers and copies stay
                // behind, so the next launch retries the entire gesture.
                if prepull_ok {
                    // The lock is only taken around the mutations, never
                    // across the unbounded registry pull above: a Native
                    // switch gesture must not stay queued behind a slow
                    // pull with no way out of the UI (review of PR #62).
                    // The listing is re-read under the lock, the last
                    // container project may have gone Native during the
                    // pull, leaving everything unrun, and the
                    // reconciliation candidates are recomputed: a
                    // concurrent gesture may have reconciled some meanwhile.
                    let _mode_guard = state.mode_switch_lock.lock().await;
                    match state.projects.service.has_container_projects().await {
                        Ok(true) => {}
                        Ok(false) => {
                            info!(
                                "[Startup] No container project left after the pre-pull, \
                                 skipping the deposit"
                            );
                            return None;
                        }
                        Err(e) => {
                            // A transient read failure is not an emptied
                            // listing, and the pre-pull already cleared the
                            // reconciliation error, so returning silently
                            // would show the pods as healthy while the
                            // rollout never ran. The failure takes the error
                            // slot and the next pass retries.
                            error!("[Startup] Projects unreadable after the pre-pull: {e}");
                            let failure =
                                publish_failure(state, format!("the projects are unreadable: {e}"))
                                    .await;
                            state.emitter.emit_serialized(
                                crate::shared::constants::events::MODE_IMAGE_PULL_COMPLETE,
                                &crate::shared::events::ImagePullComplete { batch: 0 },
                            );
                            return Some(failure);
                        }
                    }
                    // The pre-pull snapshot can be stale by now: a completed
                    // switch resolved a FRESHER configuration, a project
                    // toggle or deletion reconciled a single pod, or a .env
                    // was edited during the potentially long pull.
                    // Abandoning the rollout would leave every pending
                    // update unapplied while the successful pull already
                    // cleared the error (review of PR #63): the snapshot is
                    // re-resolved under the lock and the rollout continues,
                    // as long as the fresh spec needs no image the batch
                    // did not ensure, pulling under the lock is not an
                    // option, that rare tail is left to the next launch.
                    {
                        // Unconditional: a .env edited during the long pull
                        // advances no generation counter, yet depositing the
                        // pre-edit members would pin obsolete credentials or
                        // services until another launch (review of PR #63).
                        match mode::projects::resolve_project_pods(
                            &state.db,
                            &unit_paths.reference_dir,
                            &unit_paths.php_settings_root,
                        )
                        .await
                        {
                            Ok(fresh) => {
                                use crate::domain::units::model::PinnedImage;
                                let ensured: std::collections::HashSet<String> =
                                    images.iter().map(PinnedImage::reference).collect();
                                let mut needed = mode::units::delivered_units();
                                // The active-but-disabled pods selected for
                                // the batch are restarted below too, and a
                                // disabled pod can become stale only in the
                                // fresh snapshot (a .env edited during the
                                // pull): their fresh images must be covered
                                // as well, or the try-restart would fall
                                // back on the implicit Pull=missing under
                                // the lock (review of PR #63).
                                // Only workloads this launch can actually
                                // restart gate the images: enabled pods and
                                // the disabled ones observed active before
                                // the pull. An inactive switched-off pod
                                // merely needing its marker would otherwise
                                // leave the WHOLE rollout pending on an
                                // absent image nothing starts, on every
                                // launch (review of PR #63).
                                needed.extend(
                                    fresh
                                        .pods
                                        .iter()
                                        .filter(|pod| {
                                            pod.enabled || prepull_restarting.contains(&pod.slug)
                                        })
                                        .flat_map(mode::projects::ProjectPod::units),
                                );
                                let unensured: Vec<crate::domain::units::model::PinnedImage> =
                                    mode::images::pinned_images(&needed)
                                        .into_iter()
                                        .filter(|image| !ensured.contains(&image.reference()))
                                        .collect();
                                // An image outside the batch can have been
                                // pulled by a concurrent project gesture
                                // while this pre-pull ran: only a genuinely
                                // absent image leaves the rollout pending,
                                // checking presence is cheap and pulls
                                // nothing, so it is safe under the lock
                                // (review of PR #63). An unreachable check
                                // reads as absent conservatively.
                                let genuinely_missing = if unensured.is_empty() {
                                    false
                                } else {
                                    mode::images::missing_images(&state.podman, &unensured)
                                        .await
                                        .map_or(true, |missing| !missing.is_empty())
                                };
                                if genuinely_missing {
                                    // Pulling under the lock is not an
                                    // option, and the successful pre-pull
                                    // already cleared the error slot:
                                    // returning cleanly would report a
                                    // healthy reconciliation while the old
                                    // Units keep running (review of
                                    // PR #63). The pending state is
                                    // persisted; the dashboard's same-mode
                                    // retry (or the next launch) pulls the
                                    // fresh set and reconciles.
                                    error!(
                                        "[Startup] The fresh snapshot needs images the batch did \
                                         not ensure; the rollout is left pending"
                                    );
                                    let message = "the project configuration changed while the \
                                         images were being pulled; reconcile the containers from \
                                         the dashboard";
                                    let failure = publish_failure(state, message.into()).await;
                                    state.emitter.emit_serialized(
                                        crate::shared::constants::events::MODE_IMAGE_PULL_COMPLETE,
                                        &crate::shared::events::ImagePullComplete { batch: 0 },
                                    );
                                    return Some(failure);
                                }
                                record_refusals(state, &fresh.refused).await;
                                units = mode::units::delivered_units();
                                units.extend(
                                    fresh
                                        .pods
                                        .iter()
                                        .flat_map(mode::projects::ProjectPod::units),
                                );
                                resolved = fresh.pods;
                            }
                            Err(e) => {
                                // The rollout cannot run on a stale snapshot
                                // and the fresh one is unreadable: the error
                                // slot says so instead of a silently clean
                                // reconciliation.
                                error!("[Startup] Superseded snapshot not re-resolved: {e}");
                                let failure = publish_failure(state, e.to_string()).await;
                                state.emitter.emit_serialized(
                                    crate::shared::constants::events::MODE_IMAGE_PULL_COMPLETE,
                                    &crate::shared::events::ImagePullComplete { batch: 0 },
                                );
                                return Some(failure);
                            }
                        }
                    }
                    // A recreated Machine can be started by the user before
                    // Fadogen launches: it is observed Running (machine_booted
                    // stays false), yet its Quadlet directory lost some or
                    // all deposited files, systemd started nothing (or
                    // only a crippled subset) at that boot and the
                    // redeposit's daemon-reload never will. The remote
                    // inventory is read BEFORE the redeposit fills the
                    // directory, per file and per Unit: a pod whose ANY
                    // emitted Unit was missing, a lost member `.container`
                    // included, could not boot whole, and `start` on its
                    // possibly-active-but-incomplete service would reload
                    // nothing: it is restarted; a pod that was complete is
                    // merely started when the app itself booted the
                    // Machine, a no-op where systemd already did (review of
                    // PR #63). An unreadable inventory starts nothing
                    // beyond the app-booted case, the user may have
                    // stopped pods deliberately, and the next launch
                    // retries.
                    // The pre-pull succeeded and cleared the startup
                    // error, but the rollout, stale removal, deposit AND
                    // pod gestures, is the other half of the
                    // reconciliation: its first failure is collected here
                    // and persisted once below, or the dashboard would
                    // show the old containers as healthy while the release
                    // rollout silently failed. No generation check needed:
                    // mode_switch_lock is held.
                    let mut rollout_failure: Option<ServiceError> = None;
                    // A previous launch could not read its pre-deposit
                    // inventory: pods its Machine boot left down may still
                    // be down with current markers, invisible to every
                    // gesture below. The error stays persisted until the
                    // user's Container retry clears the token (review of
                    // PR #63).
                    // The user's own reconciliation IS the gesture the
                    // token asks for: it reads it as nothing and consumes
                    // it below (ADR 0025), where the launch can only
                    // publish it.
                    if driver == ReconcileDriver::Startup {
                        match mode::projects::inventory_unread(&unit_paths.reference_dir) {
                            Ok(true) => {
                                rollout_failure.get_or_insert(ServiceError::InitFailed(
                                    "the Quadlet inventory could not be read at a previous \
launch; reconcile the containers from the dashboard"
                                        .into(),
                                ));
                            }
                            Ok(false) => {}
                            // Indeterminate: the token may exist,
                            // reporting clean could strand a pod that
                            // missed its boot (review of PR #63).
                            Err(e) => {
                                rollout_failure.get_or_insert(ServiceError::InitFailed(format!(
                                    "the inventory-unread token could not be read: {e}"
                                )));
                            }
                        }
                    }
                    // The listing is kept beyond the boot-gesture decision:
                    // it is the remote half of the deposit short-circuit
                    // below (issue #58), an unreadable listing simply
                    // deposits everything, the pre-#58 behavior.
                    let remote_listing: Option<std::collections::HashSet<String>> =
                        match mode::units::quadlet_dir_listing(&state.podman).await {
                            Ok(remote) => Some(remote),
                            Err(e) => {
                                // With no inventory, a recreated Machine's
                                // enabled-but-inactive pods would silently
                                // stay down for good: the next launch sees
                                // a complete inventory and a current marker
                                // (review of PR #63). The failure is
                                // persisted so the dashboard offers the
                                // same-mode retry.
                                error!("[Startup] Quadlet directory not probed: {e}");
                                rollout_failure.get_or_insert(e);
                                None
                            }
                        };
                    let boot_pending: std::collections::HashMap<String, BootGesture> =
                        match &remote_listing {
                            Some(remote) => {
                                // A Machine that booted during this launch,
                                // or a recreated one whose directory holds
                                // no Fadogen file, booted with nothing to
                                // start: ADR 0017's boot exception, planned
                                // by `mode::boot::plan`, which owes nothing
                                // on a host without a Machine.
                                let mode::boot::BootPlan {
                                    virgin_machine,
                                    gestures: mut pending,
                                    incomplete,
                                } = mode::boot::plan(
                                    state.podman.channel(),
                                    machine_booted,
                                    remote,
                                    &resolved,
                                );
                                if virgin_machine
                                    && let Err(error) = mode::database::invalidate_receipts(
                                        &unit_paths.reference_dir,
                                    )
                                {
                                    let failure = publish_failure(state, error.to_string()).await;
                                    return Some(failure);
                                }
                                // Incomplete pods on an already-running,
                                // non-virgin Machine: only one actually
                                // observed running is recycled onto the
                                // redeposited files, an inactive one keeps
                                // its manual stop, the fresh files simply
                                // wait for its next start (review of
                                // PR #63). An unobservable state schedules
                                // nothing and persists instead.
                                if !incomplete.is_empty() {
                                    let pod_units: Vec<_> = incomplete
                                        .iter()
                                        .map(|pod| mode::projects::ProjectPod::pod_unit(pod))
                                        .collect();
                                    match mode::units::observe_unit_states(
                                        &state.podman,
                                        &pod_units,
                                    )
                                    .await
                                    {
                                        Ok(states) => {
                                            for (pod, pod_state) in incomplete.iter().zip(states) {
                                                if pod_needs_restart(pod, &pod_state) {
                                                    pending.insert(
                                                        pod.slug.clone(),
                                                        BootGesture::Restart,
                                                    );
                                                } else {
                                                    info!(
                                                        "[Startup] Pod {} incomplete but                                                          stopped: manual stop preserved",
                                                        pod.slug
                                                    );
                                                }
                                            }
                                        }
                                        Err(e) => {
                                            error!("[Startup] Incomplete pods not observed: {e}");
                                            rollout_failure.get_or_insert(
                                                ServiceError::MachineUnavailable(e.to_string()),
                                            );
                                        }
                                    }
                                }
                                pending
                            }
                            None => {
                                if machine_booted {
                                    // The unreadable directory may hold only
                                    // part of a pod: after the redeposit
                                    // fills the missing definitions, `start`
                                    // would not recycle an already-active
                                    // incomplete service, only `restart`
                                    // reloads it onto the complete files
                                    // (review of PR #63).
                                    resolved
                                        .iter()
                                        .filter(|pod| pod.enabled)
                                        .map(|pod| (pod.slug.clone(), BootGesture::Restart))
                                        .collect()
                                } else {
                                    // No boot gesture can be scheduled with
                                    // no inventory, and the next launch
                                    // reads a complete post-deposit
                                    // inventory: whether a down pod missed
                                    // the Machine boot or was stopped by
                                    // hand is lost for good. Invalidating
                                    // markers would make the fallback
                                    // restart revive manually stopped pods
                                    // (ADR 0017): instead a host token
                                    // keeps the error re-persisted at every
                                    // launch until the user's own Container
                                    // retry, whose explicit start gestures
                                    // repair any pod the lost boot left
                                    // down, clears it (review of PR #63).
                                    if let Err(e) = mode::projects::mark_inventory_unread(
                                        &unit_paths.reference_dir,
                                    ) {
                                        // The token IS the durable half of
                                        // this branch: depositing without it
                                        // would hand the next launch a
                                        // complete inventory and a current
                                        // marker, with the in-memory error
                                        // dead with this process, a lost
                                        // boot would never be retried. The
                                        // rollout aborts: nothing deposited,
                                        // the inventory stays incomplete and
                                        // the next launch retries whole
                                        // (review of PR #63).
                                        error!("[Startup] Inventory-unread token not written: {e}");
                                        let message = format!(
                                            "the inventory-unread token could not be written: {e}"
                                        );
                                        let failure = publish_failure(state, message).await;
                                        state.emitter.emit_serialized(
                                            crate::shared::constants::events::MODE_IMAGE_PULL_COMPLETE,
                                            &crate::shared::events::ImagePullComplete { batch: 0 },
                                        );
                                        return Some(failure);
                                    }
                                    std::collections::HashMap::new()
                                }
                            }
                        };
                    let needing = mode::projects::pods_needing_reconciliation(
                        &resolved,
                        &unit_paths.reference_dir,
                    );
                    // What a past release deposited and this one no longer
                    // delivers goes first (see
                    // `mode::units::remove_retired_units`): Mailpit's
                    // container republishes the ports of the native binary
                    // that now serves both modes.
                    match mode::units::remove_retired_units(
                        &state.podman,
                        &unit_paths.reference_dir,
                    )
                    .await
                    {
                        // Its container held 1025 and 8025 until now, and
                        // the native Mailpit, started far above, before
                        // the Engine gate, so it cannot wait for this, was
                        // refused them. The ports are free: the start is
                        // driven again, a no-op when it already succeeded.
                        Ok(true) => {
                            start_mailpit_service(
                                state.emitter.clone(),
                                state.mailpit.running.clone(),
                                state.mailpit.startup_error.clone(),
                                state.mailpit.logs.clone(),
                            )
                            .await;
                        }
                        Ok(false) => {}
                        Err(e) => {
                            error!("[Startup] Retired Units not removed: {e}");
                            rollout_failure.get_or_insert(e);
                        }
                    }
                    // A project deleted while the app was closed (or whose
                    // removal failed) left its Units deposited: the orphan
                    // files are removed before the redeposit, or the pod
                    // would keep running, hold its published port and come
                    // back at every Machine boot (review of PR #59).
                    let mut ghost_blocked: std::collections::HashSet<String> =
                        std::collections::HashSet::new();
                    if let Err(e) = mode::projects::remove_orphan_project_units(
                        &state.podman,
                        &state.db,
                        &unit_paths.reference_dir,
                    )
                    .await
                    {
                        error!("[Startup] Orphan project Units not removed: {e}");
                        rollout_failure.get_or_insert(e);
                        // A living slug still held by a deleted project's
                        // ghost must neither be redeposited nor driven,
                        // exactly like the full switch decides: overwriting
                        // the identity would adopt the possibly running
                        // ghost workload for good. The guard fails closed,
                        // uncomputable, every resolved slug is blocked
                        // (review of PR #63).
                        ghost_blocked = match mode::projects::ghost_held_living_slugs(
                            &state.db,
                            &unit_paths.reference_dir,
                        )
                        .await
                        {
                            Ok(blocked) => blocked,
                            Err(e) => {
                                error!(
                                    "[Startup] Ghost-held slugs not computed, every pod blocked: {e}"
                                );
                                resolved.iter().map(|pod| pod.slug.clone()).collect()
                            }
                        };
                        if !ghost_blocked.is_empty() {
                            use crate::domain::units::quadlet::Quadlet;
                            let blocked_files: std::collections::HashSet<String> = resolved
                                .iter()
                                .filter(|pod| ghost_blocked.contains(&pod.slug))
                                .flat_map(|pod| {
                                    pod.units()
                                        .iter()
                                        .map(Quadlet::file_name)
                                        .collect::<Vec<_>>()
                                })
                                .collect();
                            units.retain(|unit| !blocked_files.contains(&unit.file_name()));
                        }
                    }
                    // A member the .env no longer asks for is removed
                    // before the redeposit, so it cannot restart with its
                    // pod. A failed removal leaves the stale service
                    // deposited, the deposit and the marker may still
                    // advance, so only this accumulator tells the user the
                    // cleanup is pending a retry.
                    let stale =
                        mode::projects::stale_member_units(&resolved, &unit_paths.reference_dir);
                    // The pods whose stale members could not be removed: a
                    // service gesture would bring the old member back up
                    // alongside its replacement on the same port, so those
                    // pods get no gesture and no marker this launch
                    // (review of PR #63).
                    let mut stale_blocked: std::collections::HashSet<String> =
                        std::collections::HashSet::new();
                    if !stale.is_empty()
                        && let Err(e) = mode::units::remove_units(
                            &state.podman,
                            &stale,
                            &unit_paths.reference_dir,
                        )
                        .await
                    {
                        error!("[Startup] Stale member Units not removed: {e}");
                        rollout_failure.get_or_insert(e);
                        stale_blocked = resolved
                            .iter()
                            .filter(|pod| {
                                !mode::projects::stale_member_units(
                                    std::slice::from_ref(pod),
                                    &unit_paths.reference_dir,
                                )
                                .is_empty()
                            })
                            .map(|pod| pod.slug.clone())
                            .collect();
                    }
                    // A Garage member reads its configuration in a volume,
                    // and a Machine recreated since the last gesture has
                    // lost it while the reference copies still name the
                    // member: the file is written before this deposit too
                    // (ADR 0025). A pod whose file could not be written is
                    // held back exactly like one whose stale members
                    // survive, its member would restart in a loop. The
                    // pre-pull above made the image of the throwaway
                    // container present.
                    for (slug, failure) in
                        mode::garage_member::write_configs(&state.podman, &resolved).await
                    {
                        error!("[Startup] Garage configuration of {slug} not written: {failure}");
                        rollout_failure.get_or_insert(failure);
                        stale_blocked.insert(slug);
                    }
                    // An enabled pod whose stale members survive is not
                    // redeposited either: its fresh [Install] definition
                    // beside the survivor would be started by a Machine
                    // reboot on the same port, skipping only the service
                    // gesture is not enough (review of PR #63). A disabled
                    // deposit stays safe: nothing starts it at boot.
                    if !stale_blocked.is_empty() {
                        use crate::domain::units::quadlet::Quadlet;
                        let blocked_files: std::collections::HashSet<String> = resolved
                            .iter()
                            .filter(|pod| pod.enabled && stale_blocked.contains(&pod.slug))
                            .flat_map(|pod| {
                                pod.units()
                                    .iter()
                                    .map(Quadlet::file_name)
                                    .collect::<Vec<_>>()
                            })
                            .collect();
                        units.retain(|unit| !blocked_files.contains(&unit.file_name()));
                    }
                    // The file names whose rollout failed: a pod owning any
                    // of them must not be marked applied below. A broken
                    // boundary means nothing verifiably landed at all.
                    let mut failed_files: Option<std::collections::HashSet<String>> = None;
                    match mode::units::deposit_and_start(
                        &state.podman,
                        &units,
                        &unit_paths.reference_dir,
                        remote_listing.as_ref(),
                    )
                    .await
                    {
                        Ok(mut outcome) => {
                            if let Some(failure) = outcome.first_failure.take() {
                                error!("[Startup] Units not ready: {failure}");
                                rollout_failure.get_or_insert(failure);
                            }
                            failed_files = Some(outcome.failed_files);
                        }
                        Err(e) => {
                            error!("[Startup] Units not ready: {e}");
                            rollout_failure.get_or_insert(e);
                        }
                    }
                    // The pods whose deposit did not fully land are
                    // repaired exactly like the mode-switch paths: each
                    // failed file is re-pinned to its surviving host copy,
                    // or removed remotely when no copy exists, a remote
                    // member written while its copy failed would otherwise
                    // stay untracked, invisible to stale_member_units and
                    // the orphan sweep for good (review of PR #63). A
                    // boundary failure (`failed_files` still `None`) means
                    // nothing verifiably landed: EVERY resolved pod Unit is
                    // treated as unverified and repaired, or a member
                    // written remotely before the boundary broke would slip
                    // through the `Some`-only path (review of PR #63). The
                    // gestures below already skip these pods.
                    {
                        for pod in &resolved {
                            let failed_units: Vec<crate::domain::units::model::Unit> = pod
                                .units()
                                .into_iter()
                                .filter(|unit| {
                                    use crate::domain::units::quadlet::Quadlet;
                                    failed_files
                                        .as_ref()
                                        .is_none_or(|failed| failed.contains(&unit.file_name()))
                                })
                                .collect();
                            if failed_units.is_empty() {
                                continue;
                            }
                            error!(
                                "[Startup] Pod {}'s deposit did not fully land: repaired",
                                pod.slug
                            );
                            if let Err(e) = mode::manager::repair_unrecorded_units(
                                &state.podman,
                                &unit_paths,
                                &failed_units,
                            )
                            .await
                            {
                                error!("[Startup] Repair of {} failed: {e}", pod.slug);
                                rollout_failure.get_or_insert(e);
                            }
                        }
                    }
                    // Whether the shared network's rendering verifiably
                    // landed: a boot gesture on a pod whose network (or any
                    // own Unit) is not deposited would recycle a surviving
                    // deployment into a crippled one (review of PR #63). A
                    // host whose pods join no shared network has none to
                    // miss, only the batch itself to have verifiably run.
                    let shared_network = mode::units::shared_network(state.podman.channel());
                    let shared_network_deposited = failed_files.as_ref().is_some_and(|failed| {
                        use crate::domain::units::quadlet::Quadlet;
                        shared_network
                            .as_ref()
                            .is_none_or(|network| !failed.contains(&network.file_name()))
                    });
                    // A `fadogen` network created before its current
                    // options were rendered keeps the old ones for good,
                    // its generated service creating with `--ignore`. It is
                    // removed only once its file verifiably landed, or the
                    // next pod start would create it again from the old
                    // one and every launch would repeat the stop. Every
                    // deposited pod is named, a refused or ghost one too,
                    // since the stop of the network service takes down
                    // whatever requires it. A pass that blocked a pod
                    // leaves the network alone: a start would bring that
                    // pod back against the guard that blocked it. A host
                    // whose pods join no shared network reconciles none.
                    if shared_network.is_some()
                        && shared_network_deposited
                        && ghost_blocked.is_empty()
                        && stale_blocked.is_empty()
                    {
                        match mode::projects::deposited_pod_services(&unit_paths.reference_dir) {
                            Ok(pod_services) => {
                                let network = mode::units::reconcile_shared_network(
                                    &state.podman,
                                    &pod_services,
                                )
                                .await;
                                if let Some(e) = network.failure {
                                    error!("[Startup] Network options not reconciled: {e}");
                                    rollout_failure.get_or_insert(e);
                                }
                                // The pods it took down ran before this
                                // pass and come back now, failure or not:
                                // every gesture below then reads the states
                                // a pass without it would have read.
                                if let Err(e) = mode::units::start_services(
                                    &state.podman,
                                    &network.pods_to_start,
                                )
                                .await
                                {
                                    error!(
                                        "[Startup] Pods not started after the network removal: {e}"
                                    );
                                    rollout_failure.get_or_insert(e);
                                }
                            }
                            Err(e) => {
                                error!("[Startup] Deposited pods not listed: {e}");
                                rollout_failure.get_or_insert(e);
                            }
                        }
                    }
                    // A pod can outlive the app shutdown on an old
                    // configuration (a .env edited while the app was
                    // closed, a rollout that failed after its files
                    // landed). The pods whose applied marker does not
                    // record the current rendering are restarted when they
                    // actually run, the reconciliation restart ADR 0015
                    // prescribes, and marked applied only when their every
                    // Unit verifiably landed and the gesture succeeded, so
                    // any failure here is retried at the next launch. A
                    // stopped pod is marked without a start: the app never
                    // starts a pod at launch (ADR 0017), and it picks the
                    // deposited files up on its next start. The observation
                    // is fresh, taken after the deposit: a pod that went
                    // active or inactive during the pre-pull is seen as it
                    // is now, a pod gone active whose images were not in
                    // the batch (a manual start during the pull) falls back
                    // on the `Pull=missing` net. An unobservable list skips
                    // the loop entirely, markers untouched, retried at the
                    // next launch.
                    let pod_states: Option<Vec<String>> = if needing.is_empty() {
                        Some(Vec::new())
                    } else {
                        let pod_units: Vec<_> = needing
                            .iter()
                            .map(|pod| mode::projects::ProjectPod::pod_unit(pod))
                            .collect();
                        match mode::units::observe_unit_states(&state.podman, &pod_units).await {
                            Ok(states) => Some(states),
                            Err(e) => {
                                // The stale pods keep running unreconciled
                                // and the successful pre-pull already
                                // cleared the error slot: persisted, so the
                                // dashboard offers the same-mode retry
                                // (review of PR #63).
                                error!("[Startup] Pods not observed for reconciliation: {e}");
                                rollout_failure
                                    .get_or_insert(ServiceError::MachineUnavailable(e.to_string()));
                                None
                            }
                        }
                    };
                    let states_observed = pod_states.is_some();
                    if let Some(states) = pod_states {
                        for (pod, pod_state) in needing.iter().zip(states) {
                            if ghost_blocked.contains(&pod.slug) {
                                error!(
                                    "[Startup] Pod {}'s slug is held by a ghost, gesture skipped",
                                    pod.slug
                                );
                                continue;
                            }
                            if stale_blocked.contains(&pod.slug) {
                                error!(
                                    "[Startup] Pod {}'s stale members not removed, gesture skipped",
                                    pod.slug
                                );
                                continue;
                            }
                            let fully_deposited = failed_files.as_ref().is_some_and(|failed| {
                                pod.units().iter().all(|unit| {
                                    use crate::domain::units::quadlet::Quadlet;
                                    !failed.contains(&unit.file_name())
                                })
                            });
                            if let Some(gesture) = mode::projects::stale_gesture(pod, &pod_state) {
                                if !(fully_deposited && shared_network_deposited) {
                                    // Restarting onto incomplete or mixed
                                    // Quadlets would stop a working pod and
                                    // bring it back crippled: the deposit
                                    // failure already surfaced, the marker
                                    // stays pending and the next launch
                                    // retries whole (review of PR #63).
                                    error!(
                                        "[Startup] Pod {} not fully deposited, restart skipped",
                                        pod.slug
                                    );
                                    continue;
                                }
                                if gesture == mode::projects::StaleGesture::TryRestart
                                    && !prepull_restarting.contains(&pod.slug)
                                {
                                    // Active but stale only in the FRESH
                                    // snapshot (a .env edited during the
                                    // pull): its newly required images were
                                    // never in the batch, and a try-restart
                                    // would pull implicitly under the mode
                                    // lock, deferred like the full switch
                                    // defers, the pending failure keeping
                                    // the retry advertised (review of
                                    // PR #63).
                                    error!(
                                        "[Startup] Pod {} became stale during the pull: \
gesture deferred",
                                        pod.slug
                                    );
                                    rollout_failure.get_or_insert(ServiceError::InitFailed(
                                        format!(
                                            "pod {} became stale while the images were being \
pulled; its reconciliation is deferred",
                                            pod.slug
                                        ),
                                    ));
                                    continue;
                                }
                                let driven = gesture.drive(&state.podman, pod).await;
                                let outcome = if gesture == mode::projects::StaleGesture::Stop {
                                    // A pending token is consumed by the
                                    // success, folded into the result like
                                    // the switch: a surviving token repeats
                                    // this stop forever while the rollout
                                    // reads clean (review of PR #63).
                                    driven.and_then(|()| {
                                        mode::projects::clear_stop_pending(
                                            &unit_paths.reference_dir,
                                            &pod.slug,
                                        )
                                        .map_err(|e| {
                                            ServiceError::InitFailed(format!(
                                                "the stop-pending token of {} could not \
be consumed: {e}",
                                                pod.slug
                                            ))
                                        })
                                    })
                                } else {
                                    driven
                                };
                                if let Err(e) = outcome {
                                    // The Units panel only observes the
                                    // static catalog: a failed project-pod
                                    // gesture would otherwise be invisible.
                                    error!("[Startup] Pod {} not restarted: {e}", pod.slug);
                                    rollout_failure.get_or_insert(e);
                                    continue;
                                }
                            } else if let Some(gesture) = boot_pending.get(&pod.slug) {
                                if !(fully_deposited && shared_network_deposited) {
                                    // The redeposit itself failed for this
                                    // pod (or the shared network): a boot
                                    // gesture would bring it up incomplete.
                                    // The deposit failure already surfaced;
                                    // the marker stays pending and the next
                                    // launch retries.
                                    error!(
                                        "[Startup] Pod {} not fully deposited, boot gesture skipped",
                                        pod.slug
                                    );
                                    continue;
                                }
                                // The pod could not boot whole: started (a
                                // complete pod on an app-booted Machine) or
                                // restarted (a Unit was missing remotely,
                                // an active-but-incomplete service reloads
                                // nothing on `start`), the boot semantics
                                // ADR 0017 delegates to systemd, exercised
                                // once here. The marker only advances on
                                // success, so a failed gesture stays
                                // visibly pending instead of reading as
                                // applied (review of PR #63).
                                // A boot gesture only applies to a pod
                                // that did not deliberately stop since the
                                // boot: the user can `systemctl --user
                                // stop` inside the Machine during the long
                                // pull. `inactive` alone cannot tell that
                                // manual stop from a pod the boot never
                                // started (the ADR 0017 exception that MUST
                                // start): systemd's InvocationID arbitrates
                                //, present, the pod ran and its stop is
                                // preserved; absent, the boot missed it and
                                // the gesture proceeds. A `failed` state is
                                // always retried; an unobservable one
                                // drives nothing and persists (review of
                                // PR #63).
                                let manually_stopped = if pod_state == "inactive" {
                                    match mode::units::service_ran_since_boot(
                                        &state.podman,
                                        &pod.pod_service(),
                                    )
                                    .await
                                    {
                                        Ok(ran) => ran,
                                        Err(e) => {
                                            error!(
                                                "[Startup] Pod {} invocation not read: {e}",
                                                pod.slug
                                            );
                                            rollout_failure.get_or_insert(e);
                                            continue;
                                        }
                                    }
                                } else {
                                    false
                                };
                                if manually_stopped {
                                    info!(
                                        "[Startup] Pod {} stopped since the boot: gesture skipped",
                                        pod.slug
                                    );
                                } else {
                                    let outcome = gesture.drive(&state.podman, pod).await;
                                    if let Err(e) = outcome {
                                        error!(
                                            "[Startup] Pod {} not started after the boot: {e}",
                                            pod.slug
                                        );
                                        rollout_failure.get_or_insert(e);
                                        continue;
                                    }
                                }
                            } else if pod.enabled
                                && fully_deposited
                                && shared_network_deposited
                                && !match mode::projects::has_applied_marker(
                                    &unit_paths.reference_dir,
                                    &pod.slug,
                                ) {
                                    Ok(present) => present,
                                    Err(e) => {
                                        // Indeterminate marker: neither a
                                        // prior success nor its absence,
                                        // no gesture, no marking, the error
                                        // persists and the next launch
                                        // retries (review of PR #63).
                                        error!(
                                            "[Startup] Applied marker of {} unreadable: {e}",
                                            pod.slug
                                        );
                                        rollout_failure.get_or_insert(ServiceError::InitFailed(
                                            format!(
                                                "unreadable applied marker of {}: {e}",
                                                pod.slug
                                            ),
                                        ));
                                        continue;
                                    }
                                }
                            {
                                // An enabled pod observed inactive with NO
                                // marker at all: no gesture ever succeeded
                                // for it, a start that failed at a switch
                                // or a previous launch. Restarted here (a
                                // no-op nothing runs), the continuation of
                                // that failed gesture rather than a launch
                                // deciding on its own; a pod stopped by
                                // hand keeps its marker and is never
                                // revived (review of PR #63).
                                if let Err(e) = mode::units::restart_services(
                                    &state.podman,
                                    std::slice::from_ref(&pod.pod_service()),
                                )
                                .await
                                {
                                    error!("[Startup] Pod {} not restarted: {e}", pod.slug);
                                    rollout_failure.get_or_insert(e);
                                    continue;
                                }
                            }
                            // The shared network gates the marker too: with
                            // fadogen.network failed, the enabled pod's start
                            // retry above was skipped, and a current marker
                            // would hide it from every future launch
                            // (review of PR #63).
                            if fully_deposited && shared_network_deposited {
                                // The schema dump rides on the same boundary
                                // as the gesture's (issue #153): a launch has
                                // no copy to wait for, so it follows the
                                // reconciliation directly.
                                let finished = match mode::database::finish(
                                    &state.podman,
                                    &unit_paths.reference_dir,
                                    pod,
                                )
                                .await
                                {
                                    Ok(()) => {
                                        mode::schema_dump::load_into_member(&state.podman, pod)
                                            .await
                                            .map(|_| ())
                                    }
                                    Err(e) => Err(e),
                                };
                                if let Err(e) = finished {
                                    // A failed load keeps its own kind, which
                                    // the page translates.
                                    let error: AppError = match &e {
                                        ServiceError::SchemaLoadFailed { name, detail } => {
                                            ServiceError::SchemaLoadFailed {
                                                name: name.clone(),
                                                detail: detail.clone(),
                                            }
                                            .into()
                                        }
                                        _ => ServiceError::InitFailed(e.to_string()).into(),
                                    };
                                    state
                                        .record_project_reconciliation_error(
                                            &pod.project_id,
                                            &error,
                                        )
                                        .await;
                                    // Surfaced: silently missing, every
                                    // later launch restarts the healthy
                                    // pod against the same failure while
                                    // the dashboard reads clean (review of
                                    // PR #63).
                                    error!(
                                        "[Startup] Reconciliation of {} did not complete: {e}",
                                        pod.slug
                                    );
                                    rollout_failure.get_or_insert(ServiceError::InitFailed(
                                        format!(
                                            "the reconciliation of {} did not complete: {e}",
                                            pod.slug
                                        ),
                                    ));
                                } else {
                                    // This pod's reconciliation completed:
                                    // a pending gesture failure recorded
                                    // before this rollout is repaired, and
                                    // keeping it would demand a retry for
                                    // work already done (review of PR #63).
                                    state
                                        .clear_project_reconciliation_error(&pod.project_id)
                                        .await;
                                }
                            }
                        }
                    }
                    // The boot-pending pods the reconciliation loop did not
                    // handle: their marker is already current (no gesture,
                    // no marking), or the observation failed and the loop
                    // was skipped entirely, `start` is a no-op and
                    // `restart` a recycle on a pod that actually runs, so
                    // driving them on an unobserved state is safe.
                    let gestured: std::collections::HashSet<&str> = if states_observed {
                        needing.iter().map(|pod| pod.slug.as_str()).collect()
                    } else {
                        std::collections::HashSet::new()
                    };
                    for pod in resolved
                        .iter()
                        .filter(|pod| !gestured.contains(pod.slug.as_str()))
                    {
                        let Some(gesture) = boot_pending.get(&pod.slug) else {
                            continue;
                        };
                        // A pod reaching this loop has a CURRENT marker: a
                        // skipped boot gesture must invalidate it, or the
                        // next launch, its inventory repaired and complete
                        //, would find neither boot_pending nor needing nor
                        // the marker-less fallback, and the switched-on pod
                        // would stay down for good (review of PR #63).
                        // Returns the invalidation failure so the caller
                        // can chain it: a marker surviving the skip would
                        // exclude the down pod from every relaunch once the
                        // in-memory error dies with the process (review of
                        // PR #63).
                        let skip_and_invalidate = |reason: &str| -> Option<ServiceError> {
                            error!("[Startup] Pod {}: {reason}, boot gesture skipped", pod.slug);
                            match mode::projects::clear_applied_marker(
                                &unit_paths.reference_dir,
                                &pod.slug,
                            ) {
                                Ok(()) => None,
                                Err(e) => {
                                    error!(
                                        "[Startup] Applied marker of {} not invalidated: {e}",
                                        pod.slug
                                    );
                                    Some(ServiceError::InitFailed(format!(
                                        "the applied marker of {} could not be invalidated: {e}",
                                        pod.slug
                                    )))
                                }
                            }
                        };
                        if ghost_blocked.contains(&pod.slug) {
                            // No invalidation: the ghost guard blocks the
                            // deposit too, and the next launch's sweep
                            // retry re-decides from intact state.
                            error!(
                                "[Startup] Pod {}: slug held by a ghost, boot gesture skipped",
                                pod.slug
                            );
                            continue;
                        }
                        if stale_blocked.contains(&pod.slug) {
                            if let Some(e) = skip_and_invalidate("stale members not removed") {
                                chain_failure(&mut rollout_failure, e);
                            }
                            continue;
                        }
                        let fully_deposited = failed_files.as_ref().is_some_and(|failed| {
                            pod.units().iter().all(|unit| {
                                use crate::domain::units::quadlet::Quadlet;
                                !failed.contains(&unit.file_name())
                            })
                        });
                        if !(fully_deposited && shared_network_deposited) {
                            // A restart here would stop the surviving
                            // deployment and bring it back without its
                            // missing member: the deposit failure already
                            // surfaced, and the cleared marker makes the
                            // next launch retry (review of PR #63).
                            if let Some(e) = skip_and_invalidate("not fully deposited") {
                                chain_failure(&mut rollout_failure, e);
                            }
                            continue;
                        }
                        // Observed immediately before the gesture, like
                        // the reconciliation loop: an `inactive` pod was
                        // deliberately stopped since the boot and keeps its
                        // stop, a `failed` boot is still retried (review
                        // of PR #63). Unobservable: nothing is driven, the
                        // failure persists and the next launch retries.
                        match mode::units::observe_unit_states(
                            &state.podman,
                            std::slice::from_ref(&pod.pod_unit()),
                        )
                        .await
                        {
                            Ok(states)
                                if states.first().map(String::as_str) == Some("inactive") =>
                            {
                                // InvocationID arbitrates like the
                                // reconciliation loop: present, the pod ran
                                // and its manual stop is preserved; absent,
                                // the boot missed it and the ADR 0017
                                // exception drives it (review of PR #63).
                                match mode::units::service_ran_since_boot(
                                    &state.podman,
                                    &pod.pod_service(),
                                )
                                .await
                                {
                                    Ok(true) => {
                                        info!(
                                            "[Startup] Pod {} stopped since the boot: gesture skipped",
                                            pod.slug
                                        );
                                        continue;
                                    }
                                    Ok(false) => {}
                                    Err(e) => {
                                        error!(
                                            "[Startup] Pod {} invocation not read: {e}",
                                            pod.slug
                                        );
                                        rollout_failure.get_or_insert(e);
                                        continue;
                                    }
                                }
                            }
                            Ok(_) => {}
                            Err(e) => {
                                error!(
                                    "[Startup] Pod {} not observed before its boot gesture: {e}",
                                    pod.slug
                                );
                                rollout_failure
                                    .get_or_insert(ServiceError::MachineUnavailable(e.to_string()));
                                continue;
                            }
                        }
                        let mut outcome = gesture.drive(&state.podman, pod).await;
                        // A recreated Machine boots this pod on fresh
                        // volumes: its Garage member has a configuration,
                        // written above, and a cluster nobody initialized.
                        // The pod's marker is current, so no later launch
                        // would come back to it: the initialization runs
                        // here, and its failure is the gesture's, handled
                        // below like a start that did not land (ADR 0025).
                        if outcome.is_ok() {
                            // A member stopped by hand since the boot ran
                            // nothing: the marker goes, so a later pass
                            // comes back to a cluster nobody initialized.
                            outcome = match mode::garage_member::finish(&state.podman, pod).await {
                                Ok(mode::garage_member::Finished::Settled) => Ok(()),
                                Ok(mode::garage_member::Finished::Pending) => {
                                    mode::projects::clear_applied_marker(
                                        &unit_paths.reference_dir,
                                        &pod.slug,
                                    )
                                    .map_err(ServiceError::from)
                                }
                                Err(e) => Err(e),
                            };
                        }
                        match outcome {
                            Ok(()) => {
                                // Repaired: a pending gesture failure for
                                // this project is resolved by the completed
                                // boot gesture (review of PR #63).
                                state
                                    .clear_project_reconciliation_error(&pod.project_id)
                                    .await;
                            }
                            Err(e) => {
                                error!(
                                    "[Startup] Pod {} not started after the boot: {e}",
                                    pod.slug
                                );
                                rollout_failure.get_or_insert(e);
                                // The pod's marker was current, so nothing
                                // would retry this failed boot gesture: on
                                // the next launch the remote inventory is
                                // complete again and neither `needing` nor
                                // `boot_pending` would include the pod.
                                // Invalidating the marker keeps it in the
                                // reconciliation's sight (review of PR #63).
                                if let Err(e) = mode::projects::clear_applied_marker(
                                    &unit_paths.reference_dir,
                                    &pod.slug,
                                ) {
                                    error!(
                                        "[Startup] Applied marker of {} not invalidated: {e}",
                                        pod.slug
                                    );
                                    chain_failure(
                                        &mut rollout_failure,
                                        ServiceError::InitFailed(format!(
                                            "the applied marker of {} could not be \
invalidated: {e}",
                                            pod.slug
                                        )),
                                    );
                                }
                            }
                        }
                    }
                    // Every switched-on pod the pass leaves running must
                    // serve, and must not serve members that are still owed
                    // their data: a pod whose service alone came back, or a
                    // copy a killed VM interrupted, would otherwise pass for
                    // a clean launch (issues #361, #362 and #363). A pod
                    // blocked or not fully deposited already reported why.
                    // A pod no gesture of this pass drove and found serving
                    // is reconciled: a pod failure recorded before this
                    // pass, its serving check among them, is repaired, and
                    // keeping it would hold the banner over a clean pass. A
                    // driven pod's own loop decided its record.
                    let driven: std::collections::HashSet<&str> = needing
                        .iter()
                        .map(|pod| pod.slug.as_str())
                        .chain(boot_pending.keys().map(String::as_str))
                        .collect();
                    let handles = mode::manager::ModeHandles {
                        podman: &state.podman,
                        unit_paths: &unit_paths,
                        pool: &state.db,
                        emitter: &state.emitter,
                        mode_switch_lock: &state.mode_switch_lock,
                        platform: mode::Platform::current(),
                    };
                    for pod in resolved.iter().filter(|pod| {
                        pod.enabled
                            && !ghost_blocked.contains(&pod.slug)
                            && !stale_blocked.contains(&pod.slug)
                    }) {
                        let fully_deposited = failed_files.as_ref().is_some_and(|failed| {
                            pod.units().iter().all(|unit| {
                                use crate::domain::units::quadlet::Quadlet;
                                !failed.contains(&unit.file_name())
                            })
                        });
                        if !(fully_deposited && shared_network_deposited) {
                            continue;
                        }
                        match mode::serving::settle_at_launch(&handles, pod).await {
                            Ok(serving) => {
                                if serving && !driven.contains(pod.slug.as_str()) {
                                    state
                                        .clear_project_error_scoped(
                                            &pod.project_id,
                                            crate::state::ProjectErrorScope::PodReconciliation,
                                        )
                                        .await;
                                }
                            }
                            Err(e) => {
                                error!("[Startup] Pod {} not settled: {e}", pod.slug);
                                let summary = format!("pod {} is not serving: {e}", pod.slug);
                                let error: AppError = e.into();
                                state
                                    .record_project_reconciliation_error(&pod.project_id, &error)
                                    .await;
                                rollout_failure.get_or_insert(ServiceError::InitFailed(summary));
                            }
                        }
                    }
                    // C1: the rollout can have first-deposited a copy-less
                    // born-on project AFTER the early Caddy reconciliation
                    // ran with no reference copy to derive a Caddyfile
                    // from: reconciled again now that the reference states
                    // settled, or the running pod's local HTTPS domain
                    // would keep serving the fallback 404 until another
                    // toggle (review of PR #63).
                    if let Err(e) = crate::domain::services::caddy::ensure_local_proxy(
                        state.emitter.clone(),
                        &state.db,
                        &state.caddy,
                    )
                    .await
                    {
                        error!("[Startup] Proxy not re-reconciled after the rollout: {e}");
                        chain_failure(&mut rollout_failure, e);
                    }
                    // Every switched-on Octane project gets its native
                    // watcher, whatever the rollout outcome: each watcher
                    // follows its own project's recorded state, read under
                    // the lock this rollout still holds (ADR 0018).
                    crate::commands::services::mode::reconcile_all_octane_watchers(state).await;
                    // The machine-boot token is consumed only by a rollout
                    // that settled without a failure: every owed boot
                    // gesture ran, was legitimately skipped (a manual stop
                    // preserved) or left its pod visibly pending. A failed
                    // rollout keeps it, a stale token only re-schedules
                    // idempotent gestures at the next launch, where a
                    // consumed one would strand a pod the failure left down
                    // (issue #67). The clear failure is only logged for the
                    // same reason: the survivor is benign.
                    if let Err(e) = mode::projects::settle_machine_tokens(
                        &unit_paths.reference_dir,
                        rollout_failure.is_none(),
                        driver == ReconcileDriver::Gesture,
                    ) {
                        rollout_failure = Some(ServiceError::InitFailed(format!(
                            "the inventory-unread token could not be cleared: {e}"
                        )));
                    }
                    if let Some(failure) = rollout_failure {
                        let failure = publish_failure(state, failure.to_string()).await;
                        // Stored after the last completion event already
                        // refreshed the frontend cache: re-published so the
                        // banner does not wait for the next status poll.
                        state.emitter.emit_serialized(
                            crate::shared::constants::events::MODE_IMAGE_PULL_COMPLETE,
                            &crate::shared::events::ImagePullComplete { batch: 0 },
                        );
                        return Some(failure);
                    }
                    // The rollout settled cleanly AFTER the pre-pull's own
                    // completion event: a first deposit may have just
                    // birthed a copy-less project ON, and a page mounted
                    // during the rollout cached the pre-deposit state,
                    // republished so the frontend refetches the per-project
                    // switch states now, not at the next focus (review of
                    // PR #63).
                    state.emitter.emit_serialized(
                        crate::shared::constants::events::MODE_IMAGE_PULL_COMPLETE,
                        &crate::shared::events::ImagePullComplete { batch: 0 },
                    );
                    None
                } else {
                    // The rollout is skipped, but the PRESERVED remote
                    // deployment keeps its switched-on pods running: their
                    // Octane watchers must not wait for a successful
                    // pre-pull (review of PR #64). Under the lock, each
                    // watcher on its own project's mode and recorded state.
                    let _mode_guard = state.mode_switch_lock.lock().await;
                    crate::commands::services::mode::reconcile_all_octane_watchers(state).await;
                    Some(ServiceError::InitFailed(
                        "the pinned images could not all be pulled; reconcile the containers \
from the dashboard"
                            .into(),
                    ))
                }
            }
            Err(e) => {
                error!("[Startup] Unit paths unavailable: {e}");
                Some(ServiceError::InitFailed(format!(
                    "the app unit directories are unavailable: {e}"
                )))
            }
        }
    }
}

/// Publishes a reconciliation failure where the dashboard reads it, and hands
/// the same failure back to the caller: the gesture that drove the pass
/// reports it where the user clicked, and the launch simply returns it.
async fn publish_failure(state: &AppState, message: String) -> ServiceError {
    let app_error: crate::error::AppError = ServiceError::InitFailed(message.clone()).into();
    state.record_startup_reconciliation_error(&app_error).await;
    ServiceError::InitFailed(message)
}

/// Records under each project the refusal its own spec raised during a bulk
/// resolution: a project whose PHP version has no FrankenPHP image is
/// refused alone, and the rest of the pass runs (ADR 0025).
async fn record_refusals(state: &AppState, refused: &[(String, ServiceError)]) {
    for (project_id, failure) in refused {
        let app_error: crate::error::AppError =
            ServiceError::InitFailed(failure.to_string()).into();
        state
            .record_project_reconciliation_error(project_id, &app_error)
            .await;
    }
}

/// Whether a pod needing reconciliation gets a gesture from its observed
/// systemd state, see [`mode::projects::stale_gesture`].
fn pod_needs_restart(pod: &mode::projects::ProjectPod, state: &str) -> bool {
    mode::projects::stale_gesture(pod, state).is_some()
}

/// Starts Caddy and stores any error for frontend display (serialized for i18n).
/// Public for use by mode manager.
pub async fn start_caddy_services(
    emitter: EventEmitter,
    pool: &sqlx::SqlitePool,
    caddy: &caddy::CaddyServiceState,
) {
    *caddy.startup_error.write().await = None;

    if let Err(e) = caddy::start_caddy_internal(emitter, pool, caddy).await {
        handle_startup_error("Caddy", e, &caddy.startup_error).await;
    }
}

/// Starts PHP-FPM for all versions used by projects plus the default version.
/// Public for use by mode manager.
pub async fn start_php_fpm(
    pool: &sqlx::SqlitePool,
    running_fpm: Arc<RwLock<HashMap<String, php::RunningFpm>>>,
) {
    let versions = match php_repo::get_php_versions_for_fpm(pool).await {
        Ok(v) => v,
        Err(e) => {
            error!("[Startup] Failed to get PHP versions: {}", e);
            return;
        }
    };

    if versions.is_empty() {
        info!("[Startup] No PHP versions to start");
        return;
    }

    info!(
        "[Startup] Starting PHP-FPM for {} version(s): {:?}",
        versions.len(),
        versions
    );

    // Start all versions in parallel
    let handles: Vec<_> = versions
        .iter()
        .map(|version| {
            let v = version.clone();
            let fpm = running_fpm.clone();
            (
                version,
                tokio::spawn(async move {
                    if let Err(e) = php::start_fpm_internal(&v, fpm).await {
                        error!("[Startup] PHP-FPM {} failed: {}", v, e);
                    }
                }),
            )
        })
        .collect();

    tasks::join_startup_tasks(handles, |name, error| {
        error!("[Startup] PHP-FPM {name} task failed: {error}")
    })
    .await;
}

/// Starts Mailpit and stores any error for frontend display.
///
/// A no-op when it already runs: Mailpit never stops for a mode gesture
/// (ADR 0025), so a switch back to the Native mode starts the natives with
/// it already up, and its ports would refuse a second process. The manual
/// command of the Mail page keeps answering `AlreadyRunning`, that is a
/// true answer to a user gesture, while this is the automatic path.
async fn start_mailpit_service(
    emitter: EventEmitter,
    running_mailpit: Arc<RwLock<Option<mailpit::RunningMailpit>>>,
    mailpit_startup_error: Arc<RwLock<Option<serde_json::Value>>>,
    mailpit_logs: Arc<parking_lot::RwLock<VecDeque<String>>>,
) {
    if running_mailpit.read().await.is_some() {
        info!("[Startup] Mailpit already running, nothing to start");
        return;
    }

    *mailpit_startup_error.write().await = None;

    if let Err(e) = mailpit::start_mailpit_internal(emitter, running_mailpit, mailpit_logs).await {
        handle_startup_error("Mailpit", e, &mailpit_startup_error).await;
    }
}

/// Starts a shared service if auto_start is enabled.
///
/// If `post_start` is provided, it runs after a successful start (or if the service was
/// already running). Use `|| async {}` when no post-start action is needed.
async fn start_singleton_with_auto_check<F, Fut, P, PFut>(
    service_name: &str,
    should_auto_start: impl std::future::Future<Output = crate::domain::services::error::Result<bool>>,
    running: Arc<RwLock<Option<crate::domain::services::singleton::RunningSingleton>>>,
    startup_error: Arc<RwLock<Option<serde_json::Value>>>,
    start_fn: F,
    post_start: P,
) where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = crate::domain::services::error::Result<()>>,
    P: FnOnce() -> PFut,
    PFut: std::future::Future<Output = ()>,
{
    *startup_error.write().await = None;

    // The `auto_start` flag alone decides, in either mode: a shared service
    // never stops for a mode, and a Container-mode project reaches it on
    // the host gateway (ADR 0025).
    match should_auto_start.await {
        Ok(true) => {}
        Ok(false) => {
            info!(
                "[Startup] {} installed but auto_start=false, skipping",
                service_name
            );
            return;
        }
        Err(_) => return,
    }

    // A shared service never stops for a mode (ADR 0025), so a switch back
    // to the Native mode starts the natives with it already up. Its own
    // start only checks the port, which itself holds, and would report
    // `PortInUse`, not `AlreadyRunning`, and park an error on its page.
    // The manual command of the service page still answers that a running
    // port is taken: that is a true answer to a user gesture, while this is
    // the automatic path.
    let service_running = if running.read().await.is_some() {
        info!(
            "[Startup] {} already running, nothing to start",
            service_name
        );
        true
    } else {
        match start_fn().await {
            Ok(()) => true,
            Err(e) => {
                let is_already_running = e.is_already_running();
                handle_startup_error(service_name, e, &startup_error).await;
                is_already_running
            }
        }
    };

    if service_running {
        post_start().await;
    }
}

/// Starts Reverb if installed and auto_start is enabled.
async fn start_reverb_service(
    emitter: EventEmitter,
    pool: &sqlx::SqlitePool,
    state: &crate::domain::services::singleton::StandardServiceState,
) {
    start_singleton_with_auto_check(
        "Reverb",
        reverb::repository::should_auto_start(pool),
        state.running.clone(),
        state.startup_error.clone(),
        || reverb::start_reverb_internal(emitter, pool, state.running.clone(), state.logs.clone()),
        || async {},
    )
    .await;
}

/// Starts Garage if installed and auto_start is enabled.
async fn start_garage_service(
    emitter: EventEmitter,
    pool: &sqlx::SqlitePool,
    state: &crate::domain::services::singleton::StandardServiceState,
) {
    let startup_error = state.startup_error.clone();
    start_singleton_with_auto_check(
        "Garage",
        garage::repository::should_auto_start(pool),
        state.running.clone(),
        state.startup_error.clone(),
        || garage::start_garage_internal(emitter, pool, state.running.clone(), state.logs.clone()),
        || async move {
            let config = match garage::repository::get_config(pool).await {
                Ok(Some(c)) => c,
                Ok(None) => return,
                Err(e) => {
                    error!("[Startup] Failed to load Garage config: {}", e);
                    return;
                }
            };
            if !config.is_initialized
                && let Err(e) = garage::initializer::ensure_initialized(pool).await
            {
                error!("[Startup] Garage cluster initialization failed: {}", e);
                let app_error: AppError = e.into();
                *startup_error.write().await = serde_json::to_value(&app_error).ok();
            }
        },
    )
    .await;
}

/// Starts Typesense if installed and auto_start is enabled.
async fn start_typesense_service(
    emitter: EventEmitter,
    pool: &sqlx::SqlitePool,
    state: &crate::domain::services::singleton::StandardServiceState,
) {
    start_singleton_with_auto_check(
        "Typesense",
        typesense::repository::should_auto_start(pool),
        state.running.clone(),
        state.startup_error.clone(),
        || {
            typesense::start_typesense_internal(
                emitter,
                pool,
                state.running.clone(),
                state.logs.clone(),
            )
        },
        || async {},
    )
    .await;
}

/// Starts datastore services with auto_start=true.
/// Public for use by mode manager.
pub async fn start_datastore_services(
    emitter: &EventEmitter,
    pool: &sqlx::SqlitePool,
    running_services: Arc<RwLock<HashMap<String, datastore::RunningService>>>,
    service_logs: Arc<parking_lot::RwLock<HashMap<String, VecDeque<String>>>>,
    startup_errors: Arc<RwLock<HashMap<String, serde_json::Value>>>,
) {
    // Clear previous startup errors
    startup_errors.write().await.clear();

    let services = match datastore::get_auto_start_services(pool).await {
        Ok(s) => s,
        Err(e) => {
            error!("[Startup] Failed to get auto-start services: {}", e);
            return;
        }
    };

    if services.is_empty() {
        info!("[Startup] No datastore services to start");
        return;
    }

    info!(
        "[Startup] Starting {} datastore service(s): {:?}",
        services.len(),
        services.iter().map(|s| &s.id).collect::<Vec<_>>()
    );

    // Start all services in parallel
    let handles: Vec<_> = services
        .into_iter()
        .map(|service| {
            let emitter = emitter.clone();
            let pool = pool.clone();
            let running = running_services.clone();
            let logs = service_logs.clone();
            let errors = startup_errors.clone();
            (
                service.id.clone(),
                tokio::spawn(async move {
                    let service_id = &service.id;
                    if let Err(e) =
                        datastore::manager::start_service(&emitter, &pool, &service, running, logs)
                            .await
                    {
                        if e.is_already_running() {
                            info!("[Startup] {} already running, no action needed", service_id);
                        } else {
                            error!("[Startup] {} failed: {}", service_id, e);
                            let app_error: AppError = e.into();
                            if let Ok(json) = serde_json::to_value(&app_error) {
                                errors.write().await.insert(service.id, json);
                            }
                        }
                    }
                }),
            )
        })
        .collect();

    tasks::join_startup_tasks(handles, |name, error| {
        error!("[Startup] Datastore {name} task failed: {error}")
    })
    .await;
}
