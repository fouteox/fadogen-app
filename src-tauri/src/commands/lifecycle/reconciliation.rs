use super::start_mailpit_service;
use crate::AppState;
use crate::domain::services::{error::ServiceError, mode};
use crate::domain::units::model::PinnedImage;
use crate::error::AppError;
use crate::infra::podman::PodmanPort;
use log::{error, info};
use mode::{boot::BootGesture, model::UnitPaths, projects::ProjectPod};
use std::collections::{HashMap, HashSet};

mod boot;
mod deposit;
mod eligibility;
mod images;
mod inventory;
mod serving;
mod stale;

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

/// At launch, native services start first so a slow registry cannot delay local HTTPS.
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

    let unit_paths = match unit_paths {
        Ok(paths) => paths,
        Err(e) => {
            error!("[Startup] Unit paths unavailable: {e}");
            return Some(ServiceError::InitFailed(format!(
                "the app unit directories are unavailable: {e}"
            )));
        }
    };
    let batch = images::pull(state, &unit_paths).await;
    // Nothing mutates past a failed pre-pull: depositing the
    // new definitions and reloading would hand systemd, at the
    // next Machine boot, Units whose images the explicit
    // pre-pull could not fetch, the implicit `Pull=missing`
    // would retry the unavailable registry in silence and may
    // leave the pods failed (review of PR #62). The previous
    // remote state, definitions and stale members alike,
    // stays bootable as a whole; markers and copies stay
    // behind, so the next launch retries the entire gesture.
    let Some(batch) = batch else {
        // The rollout is skipped, but the PRESERVED remote
        // deployment keeps its switched-on pods running: their
        // Octane watchers must not wait for a successful
        // pre-pull (review of PR #64). Under the lock, each
        // watcher on its own project's mode and recorded state.
        let _mode_guard = state.mode_switch_lock.lock().await;
        crate::commands::services::mode::reconcile_all_octane_watchers(state).await;
        return Some(ServiceError::InitFailed(
            "the pinned images could not all be pulled; reconcile the containers \
from the dashboard"
                .into(),
        ));
    };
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
            let failure = publish_failure(state, format!("the projects are unreadable: {e}")).await;
            refresh_status(state);
            return Some(failure);
        }
    }

    let mut resolved = match images::refresh(state, &unit_paths, &batch).await {
        Ok(pods) => pods,
        Err(e) => return Some(e),
    };
    // A project whose data is being copied out of its pod is left to the
    // gesture that copies it: a redeposit or a restart would stop the member
    // under the copy. Tried and never waited for, the gates being entered
    // before the lock this pass holds. The others stay ours to the end.
    let mut entered = Vec::with_capacity(resolved.len());
    let candidates = resolved.len();
    resolved.retain(
        |pod| match state.projects.gates.try_enter(&pod.project_id) {
            Some(gate) => {
                entered.push(gate);
                true
            }
            None => {
                info!(
                    "[Startup] Pod {} left to the gesture on its project",
                    pod.slug
                );
                false
            }
        },
    );
    let every_project_free = resolved.len() == candidates;
    let mut rollout_failure = None;
    let inventory = match inventory::observe(
        state,
        &unit_paths,
        &resolved,
        driver,
        machine_booted,
        &mut rollout_failure,
    )
    .await
    {
        Ok(plan) => plan,
        Err(e) => return Some(e),
    };
    let needing = mode::projects::pods_needing_reconciliation(&resolved, &unit_paths.reference_dir);

    let deposit = deposit::apply(
        state,
        &unit_paths,
        &resolved,
        inventory.remote_listing.as_ref(),
        every_project_free,
        &mut rollout_failure,
    )
    .await;
    let rollout = Rollout {
        state,
        unit_paths: &unit_paths,
        resolved: &resolved,
        needing: &needing,
        boot_pending: &inventory.boot_pending,
        deposit,
    };
    let observed = rollout
        .reconcile_stale(&batch.restarting, &mut rollout_failure)
        .await;
    rollout.boot_remaining(observed, &mut rollout_failure).await;
    rollout.check_serving(&mut rollout_failure).await;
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
    // same reason: the survivor is benign. A pod left to another gesture
    // was not looked at, so its boot may still be owed.
    if let Err(e) = mode::markers::settle_machine_tokens(
        &unit_paths.reference_dir,
        rollout_failure.is_none() && every_project_free,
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
        refresh_status(state);
        return Some(failure);
    }
    // The rollout settled cleanly AFTER the pre-pull's own
    // completion event: a first deposit may have just
    // birthed a copy-less project ON, and a page mounted
    // during the rollout cached the pre-deposit state,
    // republished so the frontend refetches the per-project
    // switch states now, not at the next focus (review of
    // PR #63).
    refresh_status(state);
    None
}

struct Rollout<'a> {
    state: &'a AppState,
    unit_paths: &'a UnitPaths,
    resolved: &'a [ProjectPod],
    needing: &'a [&'a ProjectPod],
    boot_pending: &'a HashMap<String, BootGesture>,
    deposit: Deposit<'a>,
}

struct Deposit<'a> {
    ghost_blocked: HashSet<String>,
    stale_blocked: HashSet<String>,
    deposited: HashSet<&'a str>,
    shared_network_deposited: bool,
}

/// Chains a later failure into the rollout accumulator instead of
/// dropping it: the first failure stays first, the new one is appended so
/// nothing surfaced disappears (review of PR #63).
fn chain_failure(slot: &mut Option<ServiceError>, failure: ServiceError) {
    *slot = Some(match slot.take() {
        Some(original) => ServiceError::InitFailed(format!("{original}; {failure}")),
        None => failure,
    });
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

fn refresh_status(state: &AppState) {
    // Batch zero refreshes listeners without clearing a live pull's progress.
    state.emitter.emit_serialized(
        crate::shared::constants::events::MODE_IMAGE_PULL_COMPLETE,
        &crate::shared::events::ImagePullComplete { batch: 0 },
    );
}

impl Deposit<'_> {
    fn complete(&self, pod: &ProjectPod) -> bool {
        self.shared_network_deposited && self.deposited.contains(pod.project_id.as_str())
    }
}
