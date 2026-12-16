//! Tauri commands for VPS provisioning.

use tauri::{AppHandle, Manager, State};
use tokio_util::sync::CancellationToken;

use crate::AppState;
use crate::commands::teams::{broadcast_and_notify, require_current_team_id, service_with_key};
use crate::domain::dns01::{binding::require_acme_email, provider::Dns01Provider};
use crate::domain::identity;
use crate::domain::servers::error::ServerError;
use crate::domain::servers::provisioning::{self, model::ProvisioningEvent};
use crate::domain::servers::service::ServerService;
use crate::domain::settings::repository as settings_repo;
use crate::domain::teams::model::{ServerStatus, TeamRole};
use crate::domain::teams::service::TeamService;
use crate::error::Result;
use crate::shared::constants::events;
use crate::shared::events as ev;
use crate::state::{ProvisioningRun, ProvisioningRuns};

/// Registers an in-flight provisioning run and frees the slot when dropped.
///
/// Holding one of these is what makes a server's provisioning single-flight:
/// [`ProvisioningGuard::register`] rejects a second run for the same server while
/// one is in flight, and the `Drop` impl removes the registration on every exit
/// path (success, error, cancellation, or panic) so the slot never stays stuck.
/// A rotation deferred through [`ProvisioningGuard::register_rotation`] starts once
/// the slot is released.
pub(super) struct ProvisioningGuard {
    runs: ProvisioningRuns,
    server_id: String,
}

impl ProvisioningGuard {
    /// Reserves the run slot for `server_id`, returning the guard and the
    /// cancellation token to hand to the runner. Errors if a run is already in
    /// flight for that server, leaving the existing run (and its token) intact.
    pub(super) fn register(
        runs: &ProvisioningRuns,
        server_id: &str,
    ) -> Result<(Self, CancellationToken)> {
        let token = CancellationToken::new();
        {
            let mut guard = runs.lock();
            if guard.contains_key(server_id) {
                return Err(ServerError::InvalidInput(
                    "A provisioning run is already in progress for this server".to_string(),
                )
                .into());
            }
            guard.insert(
                server_id.to_string(),
                ProvisioningRun {
                    cancel: token.clone(),
                    rotation: false,
                    deferred: None,
                },
            );
        }
        Ok((
            Self {
                runs: runs.clone(),
                server_id: server_id.to_string(),
            },
            token,
        ))
    }

    /// Reserves the slot for a key rotation. When another kind of run holds it, keeps
    /// `restart` to start once that run releases the slot and returns `None`; a later
    /// rotation waiting behind the same run is dropped, since one restart covers it.
    /// Behind a rotation already in flight nothing waits: that rotation covers the
    /// server and runs again when a removal lands meanwhile, while a copy queued behind
    /// it would restart a failed or cancelled rotation forever.
    pub(super) fn register_rotation(
        runs: &ProvisioningRuns,
        server_id: &str,
        restart: impl FnOnce() + Send + 'static,
    ) -> Option<(Self, CancellationToken)> {
        let token = CancellationToken::new();
        {
            let mut guard = runs.lock();
            if let Some(run) = guard.get_mut(server_id) {
                if !run.rotation && run.deferred.is_none() {
                    run.deferred = Some(Box::new(restart));
                }
                return None;
            }
            guard.insert(
                server_id.to_string(),
                ProvisioningRun {
                    cancel: token.clone(),
                    rotation: true,
                    deferred: None,
                },
            );
        }
        Some((
            Self {
                runs: runs.clone(),
                server_id: server_id.to_string(),
            },
            token,
        ))
    }
}

impl Drop for ProvisioningGuard {
    fn drop(&mut self) {
        let deferred = self
            .runs
            .lock()
            .remove(&self.server_id)
            .and_then(|run| run.deferred);
        // Started once the lock is released, so the waiting rotation can take the slot.
        if let Some(start) = deferred {
            start();
        }
    }
}

/// Provisions a server: installs the Ansible runtime + roles on the target,
/// always creates the dedicated `deploy` user with the server's managed key,
/// hardens the server, then records the managed user. Progress and logs stream
/// via `provisioning:progress` / `provisioning:log` events.
#[tauri::command]
#[specta::specta]
pub async fn provision_server(server_id: String, state: State<'_, AppState>) -> Result<()> {
    let team_id = require_current_team_id(&state).await?;
    let service = ServerService::new(service_with_key(&state)?);

    // Reserve the run slot before touching the blob, so a concurrent invocation
    // for the same server is rejected without ever flipping the status twice.
    let (_run_guard, cancel) = ProvisioningGuard::register(&state.provisioning, &server_id)?;

    // Reflect the in-flight state in the blob so the UI and peers see it. A team blob no
    // peer can fetch does not stop the run: it is reported once the run completes.
    let blob_update = service
        .set_server_status(&team_id, &server_id, ServerStatus::Provisioning)
        .await?;
    let mut synchronized = broadcast_and_notify(&state, &team_id, Some(blob_update)).await;

    // Materialize the Cloudflare tunnel (create it via the API) if one was
    // requested but not yet created. Done here, while the initial credentials
    // still work, so the connector token is ready before the playbooks run.
    match service
        .materialize_tunnel_if_needed(&team_id, &server_id)
        .await
    {
        Ok(Some(blob_update)) => {
            synchronized =
                synchronized.and(broadcast_and_notify(&state, &team_id, Some(blob_update)).await);
        }
        Ok(None) => {}
        Err(e) => {
            if let Ok(blob_update) = service
                .set_server_status(&team_id, &server_id, ServerStatus::Failed)
                .await
            {
                log_unsynchronized(broadcast_and_notify(&state, &team_id, Some(blob_update)).await);
            }
            return Err(e.into());
        }
    }

    let server = service.get_server(&team_id, &server_id).await?;

    let emitter = state.emitter.clone();
    let event_server_id = server_id.clone();
    let result =
        provisioning::service::provision(&state.db, server, cancel, move |event| match event {
            ProvisioningEvent::Progress(progress) => emitter.emit_serialized(
                events::PROVISIONING_PROGRESS,
                &ev::ProvisioningProgress {
                    server_id: event_server_id.clone(),
                    progress,
                },
            ),
            ProvisioningEvent::Log(line) => emitter.emit_serialized(
                events::PROVISIONING_LOG,
                &ev::ProvisioningLog {
                    server_id: event_server_id.clone(),
                    line,
                },
            ),
        })
        .await;

    let managed_username = match result {
        Ok(username) => username,
        Err(e) => {
            // Surface the failure in the blob; the server can be provisioned again.
            if let Ok(blob_update) = service
                .set_server_status(&team_id, &server_id, ServerStatus::Failed)
                .await
            {
                log_unsynchronized(broadcast_and_notify(&state, &team_id, Some(blob_update)).await);
            }
            return Err(e.into());
        }
    };

    // Commit on success: future operations connect as the managed user via the
    // dedicated managed key (root login and password auth are now disabled).
    let blob_update = service
        .mark_provisioned(&team_id, &server_id, managed_username)
        .await?;
    synchronized.and(broadcast_and_notify(&state, &team_id, Some(blob_update)).await)
}

/// Deposits a dedicated DNS-01 token for `provider` and `zone` on a
/// provisioned server, in the production proxy's configuration directory, then
/// records the credential on the server. The token is typed by the user for
/// this challenge and limited to the DNS of `zone`, never an integration's
/// credential, and the team blob never holds it. Depositing again for the same
/// zone replaces its file. Progress and logs stream over the provisioning
/// events.
#[tauri::command]
#[specta::specta]
pub async fn configure_server_dns_provider(
    server_id: String,
    provider: Dns01Provider,
    zone: String,
    token: String,
    state: State<'_, AppState>,
) -> Result<()> {
    let team_id = require_current_team_id(&state).await?;
    let service = ServerService::new(service_with_key(&state)?);
    // Refused before the host changes: the blob write comes after the deposit.
    let server = service
        .get_server_for_admin(&team_id, &server_id, "Configure a DNS-01 provider")
        .await?;

    let credential = provisioning::dns01_token::credential(provider, &zone)?;
    // The token serves only ACME challenges, which register with this email.
    require_acme_email(settings_repo::get_acme_email(&state.db).await?.as_deref())?;

    // Never races a provisioning run on the same server.
    let (_run_guard, cancel) = ProvisioningGuard::register(&state.provisioning, &server_id)?;

    let emitter = state.emitter.clone();
    let event_server_id = server_id.clone();
    provisioning::dns01_token::deposit_token(
        &state.db,
        &server,
        &credential,
        &token,
        &cancel,
        &mut |event| match event {
            ProvisioningEvent::Progress(progress) => emitter.emit_serialized(
                events::PROVISIONING_PROGRESS,
                &ev::ProvisioningProgress {
                    server_id: event_server_id.clone(),
                    progress,
                },
            ),
            ProvisioningEvent::Log(line) => emitter.emit_serialized(
                events::PROVISIONING_LOG,
                &ev::ProvisioningLog {
                    server_id: event_server_id.clone(),
                    line,
                },
            ),
        },
    )
    .await?;

    // Recorded once the file is on the server, so the blob never names a
    // provider whose token is missing.
    let blob_update = service
        .register_dns01_credential(&team_id, &server_id, credential)
        .await?;
    broadcast_and_notify(&state, &team_id, Some(blob_update)).await
}

/// Re-provisions an already-provisioned server: reconnects as the privileged
/// `admin` identity (the initial credentials were wiped at first provisioning)
/// and re-runs the provisioning playbooks (idempotent). Progress/logs stream over
/// the same provisioning events; cancellable via [`cancel_provisioning`].
///
/// The server's status is set to `Provisioning` during the run and restored to
/// `Ready` afterward (success or failure), re-provisioning never undoes the
/// provisioned fact, so it never reverts to `Failed`.
#[tauri::command]
#[specta::specta]
pub async fn reprovision_server(server_id: String, state: State<'_, AppState>) -> Result<()> {
    let team_id = require_current_team_id(&state).await?;
    let service = ServerService::new(service_with_key(&state)?);

    // Refused before the host changes: both status writes around the run are
    // best effort and would let a member's run through.
    let server = service
        .get_server_for_admin(&team_id, &server_id, "Re-provision a server")
        .await?;
    if server.managed_username.is_none() {
        return Err(ServerError::InvalidInput(
            "Server is not provisioned yet. Provision it first".to_string(),
        )
        .into());
    }

    // Reserve the run slot up front; rejects re-entry while a provision or another
    // reprovision is already in flight for this server (both share the map).
    let (_run_guard, cancel) = ProvisioningGuard::register(&state.provisioning, &server_id)?;

    let mut synchronized = Ok(());
    if let Ok(blob_update) = service
        .set_server_status(&team_id, &server_id, ServerStatus::Provisioning)
        .await
    {
        synchronized = broadcast_and_notify(&state, &team_id, Some(blob_update)).await;
    }

    let emitter = state.emitter.clone();
    let event_server_id = server_id.clone();
    let result =
        provisioning::service::reprovision(&state.db, server, cancel, move |event| match event {
            ProvisioningEvent::Progress(progress) => emitter.emit_serialized(
                events::PROVISIONING_PROGRESS,
                &ev::ProvisioningProgress {
                    server_id: event_server_id.clone(),
                    progress,
                },
            ),
            ProvisioningEvent::Log(line) => emitter.emit_serialized(
                events::PROVISIONING_LOG,
                &ev::ProvisioningLog {
                    server_id: event_server_id.clone(),
                    line,
                },
            ),
        })
        .await;

    // Re-provisioning doesn't change the provisioned fact: restore Ready whatever
    // the outcome (the error, if any, surfaces through the returned Result).
    if let Ok(blob_update) = service
        .set_server_status(&team_id, &server_id, ServerStatus::Ready)
        .await
    {
        synchronized =
            synchronized.and(broadcast_and_notify(&state, &team_id, Some(blob_update)).await);
    }

    result?;
    synchronized
}

/// Cancels an in-flight provisioning run for `server_id`, if any.
#[tauri::command]
#[specta::specta]
pub async fn cancel_provisioning(server_id: String, state: State<'_, AppState>) -> Result<()> {
    if let Some(run) = state.provisioning.lock().get(&server_id) {
        run.cancel.cancel();
    }
    Ok(())
}

// =============================================================================
// SSH-KEY ROTATION (credential rotation, Phase B)
// =============================================================================

/// Spawns a background rotation task for every provisioned server of `team_id`
/// still exposed at the current generation. Each task is single-flighted, so
/// calling this again (after a removal, on resume, or for a retry) never
/// double-runs a server already in flight.
pub(crate) async fn spawn_pending_rotations(app: &AppHandle, team_id: &str, secret_key: &str) {
    let state = app.state::<AppState>();
    let service = ServerService::new(TeamService::with_key(
        state.db.clone(),
        secret_key.to_string(),
    ));
    match service.servers_needing_rotation(team_id).await {
        Ok(server_ids) => {
            for server_id in server_ids {
                spawn_rotation(app, team_id.to_string(), secret_key.to_string(), server_id);
            }
        }
        Err(e) => {
            log::warn!(
                "[Rotation] Failed to list servers needing rotation for team {team_id}: {e}"
            );
        }
    }
}

/// Drives pending SSH-key rotations for a SINGLE team if the current identity
/// administers it. Wired to the `team:blob-updated` event so a server that
/// becomes exposed via a sync **merge** (on a device that didn't perform the
/// removal) is rotated without waiting for an app restart. Idempotent and
/// single-flighted, so the storm of blob updates a rotation itself emits cannot
/// loop (an in-flight or already-settled server is skipped).
pub(crate) async fn resume_team_rotations(app: AppHandle, team_id: String) {
    let state = app.state::<AppState>();
    let Ok(secret_key) = identity::service::require_private_key() else {
        return;
    };
    // Only an admin can rotate (mutate the blob); skip otherwise.
    let team_service = TeamService::with_key(state.db.clone(), secret_key.clone());
    match team_service.get_team(&team_id).await {
        Ok(team) if team.role == TeamRole::Admin => {
            spawn_pending_rotations(&app, &team_id, &secret_key).await;
        }
        Ok(_) => {}
        Err(e) => log::debug!("[Rotation] Skipping rotation drive for team {team_id}: {e}"),
    }
}

/// Resumes pending SSH-key rotations across every team the current identity
/// administers, for the device that picks the work back up after a restart (or
/// the first admin online after the one that started it went away). A non-admin
/// holds no signing key and cannot rotate, so its teams are skipped.
pub(crate) async fn resume_pending_rotations(app: AppHandle) {
    let state = app.state::<AppState>();
    let Ok(secret_key) = identity::service::require_private_key() else {
        return;
    };
    let teams = match TeamService::with_key(state.db.clone(), secret_key.clone())
        .list_teams()
        .await
    {
        Ok(teams) => teams,
        Err(e) => {
            log::warn!("[Rotation] Failed to list teams for rotation resume: {e}");
            return;
        }
    };
    for team in teams {
        if team.role == TeamRole::Admin {
            spawn_pending_rotations(&app, &team.id, &secret_key).await;
        }
    }
}

/// Spawns the per-server rotation task on the async runtime (fire-and-forget).
fn spawn_rotation(app: &AppHandle, team_id: String, secret_key: String, server_id: String) {
    let app = app.clone();
    tauri::async_runtime::spawn(rotate_server(app, team_id, secret_key, server_id));
}

/// Rotates one server's SSH keypairs in the background, then rotates it again when a
/// member removal advanced the team generation past the one the run targeted, so the
/// just-removed member's freshly deployed key is revoked too. The generation is read
/// before the run takes its slot, so that retrying that read never holds the slot, and
/// again only after [`rotate_server_inner`] returns and its run guard is dropped: a
/// removal persisted up to that read is caught here, including one whose own trigger
/// found the slot still held, and a later one finds the slot free. Both reads retry until
/// they succeed, so that a transient failure never drops the second run, and a trigger that
/// finds a rotation of the server running leaves the server to it before reading anything.
async fn rotate_server(app: AppHandle, team_id: String, secret_key: String, server_id: String) {
    // A rotation of this server in flight reads the generation again once it releases its
    // slot, so a trigger arriving meanwhile has nothing to add.
    let rotating = app
        .state::<AppState>()
        .provisioning
        .lock()
        .get(&server_id)
        .is_some_and(|run| run.rotation);
    if rotating {
        return;
    }
    let Some(target_generation) =
        read_until_found(|| read_generation(&app, &team_id, &secret_key)).await
    else {
        return;
    };
    if rotate_server_inner(&app, &team_id, &secret_key, &server_id, target_generation)
        .await
        .is_none()
    {
        return;
    }
    let generation = read_until_found(|| read_generation(&app, &team_id, &secret_key)).await;
    if runs_again(generation, target_generation) {
        log::info!("[Rotation] Server {server_id} was exposed again by a removal; rotating again");
        spawn_rotation(&app, team_id, secret_key, server_id);
    }
}

/// What a read that decides whether a rotation runs found.
#[derive(Debug, PartialEq)]
enum Read<T> {
    Found(T),
    /// The team is gone, so that no rotation is owed any more.
    Gone,
    Failed,
}

/// How long [`read_until_found`] retries a failing read. A restart resumes the pending
/// rotations past it.
const READ_RETRY_HORIZON: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

/// Runs `read` until it finds a value or the team is gone, waiting after each failure from
/// one second, doubling up to five minutes, and gives up after [`READ_RETRY_HORIZON`]. A
/// read that decides whether a rotation runs retries a transient failure, since the member
/// removal it would show has no other trigger.
async fn read_until_found<T, F, Fut>(mut read: F) -> Option<T>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Read<T>>,
{
    let started = tokio::time::Instant::now();
    let mut delay = std::time::Duration::from_secs(1);
    loop {
        match read().await {
            Read::Found(value) => return Some(value),
            Read::Gone => return None,
            Read::Failed if started.elapsed() >= READ_RETRY_HORIZON => {
                log::error!(
                    "[Rotation] A read failed for a day; the next restart resumes the pending rotations"
                );
                return None;
            }
            Read::Failed => {
                tokio::time::sleep(delay).await;
                delay = (delay * 2).min(std::time::Duration::from_secs(5 * 60));
            }
        }
    }
}

/// Reads the rotation generation of `team_id`, telling a team that is gone from a failure.
async fn read_generation(app: &AppHandle, team_id: &str, secret_key: &str) -> Read<u64> {
    let state = app.state::<AppState>();
    let service = ServerService::new(TeamService::with_key(
        state.db.clone(),
        secret_key.to_string(),
    ));
    let result = service.rotation_generation(team_id).await;
    let read = generation_read(&result);
    if let (Read::Failed, Err(e)) = (&read, &result) {
        log::warn!("[Rotation] Team {team_id} generation read failed, retrying: {e}");
    }
    read
}

/// What the rotation generation read as `result` found: a missing team is gone, and any
/// other error a failure worth retrying.
fn generation_read(result: &std::result::Result<u64, ServerError>) -> Read<u64> {
    match result {
        Ok(generation) => Read::Found(*generation),
        Err(ServerError::Team(crate::domain::teams::error::TeamError::NotFound(_))) => Read::Gone,
        Err(_) => Read::Failed,
    }
}

/// Whether a rotation that targeted `target_generation` runs again, given the generation
/// read once its slot was released, or `None` when the team is gone.
fn runs_again(generation: Option<u64>, target_generation: u64) -> bool {
    generation.is_some_and(|generation| generation > target_generation)
}

/// Runs one full rotation of a server's SSH keypairs, recording the lifecycle in
/// the blob (`InProgress` → `Done` / `Failed`) and broadcasting each transition so
/// the rotation guide updates live for every member. The run guard is held for the
/// whole function and released on return.
///
/// Single-flighted through the shared provisioning slot: if a provision, reprovision,
/// deployment or secret publication is running for this server, this run starts again
/// once that run releases the slot; if another rotation is, this run is skipped, as
/// that rotation covers the server. Cancellable via [`cancel_provisioning`] (shared
/// token map).
///
/// Returns `target_generation`, which the caller read before the run, once the run held
/// the slot, so that the caller can check, after the slot is released, whether a removal
/// advanced the team past it, or `None` when another run covers the server.
async fn rotate_server_inner(
    app: &AppHandle,
    team_id: &str,
    secret_key: &str,
    server_id: &str,
    target_generation: u64,
) -> Option<u64> {
    let state = app.state::<AppState>();

    // Reserve the shared run slot first. When a provisioning run, a deployment or a
    // secret publication holds it, this rotation starts again once that run releases
    // the slot, so a removal landing meanwhile still gets rotated. Another rotation in
    // flight already covers the server.
    let restart = {
        let app = app.clone();
        let (team_id, secret_key, server_id) = (
            team_id.to_string(),
            secret_key.to_string(),
            server_id.to_string(),
        );
        move || spawn_rotation(&app, team_id, secret_key, server_id)
    };
    let Some((_run_guard, cancel)) =
        ProvisioningGuard::register_rotation(&state.provisioning, server_id, restart)
    else {
        log::info!("[Rotation] Server {server_id} is busy; skipped or waiting for its run");
        return None;
    };

    let service = ServerService::new(TeamService::with_key(
        state.db.clone(),
        secret_key.to_string(),
    ));

    let server = match service.get_server(team_id, server_id).await {
        Ok(server) => server,
        Err(e) => {
            mark_rotation_failed(&state, &service, team_id, server_id, &e.to_string()).await;
            return Some(target_generation);
        }
    };
    // A settled server needs nothing. Otherwise it is rotated over the network
    // when it is provisioned (SSH keys, plus the tunnel connector token if
    // tunneled) or when an unprovisioned server still has a secret live on a
    // host/edge: a materialized tunnel (its connector token must be torn down) or
    // a cloud bootstrap key (root's authorized_keys must be rotated). An
    // unprovisioned server with nothing deployed is regenerated in-blob at
    // removal/merge.
    if !server.is_exposed(target_generation) {
        return Some(target_generation);
    }
    let provisioned = server.is_provisioned();
    let has_materialized_tunnel = server.has_materialized_tunnel();
    let has_exposed_bootstrap = server.has_exposed_bootstrap();
    if !provisioned && !has_materialized_tunnel && !has_exposed_bootstrap {
        return Some(target_generation);
    }

    // Flag in-progress so the UI and peers see the rotation start.
    match service.mark_rotation_in_progress(team_id, server_id).await {
        Ok(blob_update) => {
            log_unsynchronized(broadcast_and_notify(&state, team_id, Some(blob_update)).await)
        }
        Err(e) => {
            log::warn!("[Rotation] Failed to flag server {server_id} in-progress: {e}");
            return Some(target_generation);
        }
    }

    let emitter = state.emitter.clone();
    let event_server_id = server_id.to_string();
    let mut on_event = move |event| match event {
        ProvisioningEvent::Progress(progress) => emitter.emit_serialized(
            events::PROVISIONING_PROGRESS,
            &ev::ProvisioningProgress {
                server_id: event_server_id.clone(),
                progress,
            },
        ),
        ProvisioningEvent::Log(line) => emitter.emit_serialized(
            events::PROVISIONING_LOG,
            &ev::ProvisioningLog {
                server_id: event_server_id.clone(),
                line,
            },
        ),
    };

    // Unprovisioned server: the rotation depends on which secret is live where.
    if !provisioned {
        // Custom server with only a materialized tunnel (no bootstrap key): there
        // is no host to redeploy a connector on, so tear the exposed tunnel down at
        // Cloudflare. `dematerialize_tunnel` settles the server atomically (to the
        // generation read under the same blob lock) once the token is dead, so a
        // concurrent removal landing during the slow teardown can't strand it;
        // afterwards it is a plain unprovisioned, tunnel-less server that the
        // in-blob regeneration path owns. The next provisioning re-materializes a
        // fresh tunnel born at the current generation.
        if has_materialized_tunnel && !has_exposed_bootstrap {
            on_event(ProvisioningEvent::Progress(
                "Tearing down the exposed Cloudflare tunnel…".to_string(),
            ));
            match service.dematerialize_tunnel(team_id, server_id).await {
                Ok(blob_update) => {
                    log_unsynchronized(
                        broadcast_and_notify(&state, team_id, Some(blob_update)).await,
                    );
                    log::info!("[Rotation] Server {server_id} tunnel torn down");
                }
                Err(e) => {
                    log::warn!("[Rotation] Server {server_id} tunnel teardown failed: {e}");
                    mark_rotation_failed(&state, &service, team_id, server_id, &e.to_string())
                        .await;
                }
            }
            return Some(target_generation);
        }

        // Cloud server created but not yet provisioned (has_exposed_bootstrap):
        // root is still reachable directly on port 22 (the host isn't hardened
        // until provisioning completes). If a half-finished provisioning also
        // materialized a tunnel, tear that down first (without settling, the
        // bootstrap and tunnel settle together below, with the same re-run
        // semantics, so a removal advancing the generation mid-rotation re-runs the
        // whole thing instead of marking the server settled while a just-removed
        // member still holds the freshly deployed root key). Then rotate the
        // exposed bootstrap key and settle.
        if has_materialized_tunnel {
            on_event(ProvisioningEvent::Progress(
                "Tearing down the exposed Cloudflare tunnel…".to_string(),
            ));
            match service
                .teardown_materialized_tunnel(team_id, server_id)
                .await
            {
                Ok(blob_update) => log_unsynchronized(
                    broadcast_and_notify(&state, team_id, Some(blob_update)).await,
                ),
                Err(e) => {
                    log::warn!("[Rotation] Server {server_id} tunnel teardown failed: {e}");
                    mark_rotation_failed(&state, &service, team_id, server_id, &e.to_string())
                        .await;
                    return Some(target_generation);
                }
            }
        }

        if let Err(e) =
            rotate_bootstrap_phase(&state, &service, team_id, server_id, &cancel, &mut on_event)
                .await
        {
            log::warn!("[Rotation] Server {server_id} bootstrap rotation failed: {e}");
            mark_rotation_failed(&state, &service, team_id, server_id, &e.to_string()).await;
            return Some(target_generation);
        }

        settle_rotation(&state, &service, team_id, server_id, target_generation).await;
        return Some(target_generation);
    }

    // A prior tunnel rotation interrupted *after* persisting the replacement tunnel
    // left the crash anchor (`previous_tunnel_id`) set. The host may then be
    // reachable only THROUGH the half-swapped tunnel, so the SSH phase (which
    // connects over it) can't run until the tunnel reconcile repoints DNS to a live
    // connector. Hence the phase order flips by reachability:
    //  - fresh: SSH first (reachable via the current tunnel/direct), then the tunnel.
    //  - resume mid-cutover: reconcile the tunnel first (restores reachability), THEN
    //    SSH, which also revokes any key a removal exposed since the cutover began.
    // Either way the generation is settled only AFTER both the SSH purge and the
    // tunnel cutover succeed, so a settle never advances past a still-live key.
    let mid_tunnel_cutover = server
        .tunnel
        .as_ref()
        .is_some_and(|t| t.previous_tunnel_id.is_some());

    let outcome = if mid_tunnel_cutover {
        match rotate_tunnel_phase(
            &state,
            &service,
            team_id,
            server_id,
            target_generation,
            &cancel,
            &mut on_event,
        )
        .await
        {
            Ok(()) => {
                run_ssh_rotation(&state, &service, team_id, server_id, &cancel, &mut on_event).await
            }
            Err(e) => Err(e),
        }
    } else {
        match run_ssh_rotation(&state, &service, team_id, server_id, &cancel, &mut on_event).await {
            Ok(()) if has_materialized_tunnel => {
                rotate_tunnel_phase(
                    &state,
                    &service,
                    team_id,
                    server_id,
                    target_generation,
                    &cancel,
                    &mut on_event,
                )
                .await
            }
            other => other,
        }
    };

    if let Err(e) = outcome {
        log::warn!("[Rotation] Server {server_id} rotation failed: {e}");
        mark_rotation_failed(&state, &service, team_id, server_id, &e.to_string()).await;
        return Some(target_generation);
    }

    // Settle by advancing the server to the generation this run targeted, the
    // single point that advances the generation, reached only after BOTH the SSH
    // purge and (if tunneled) the tunnel cutover succeeded. If a removal advanced
    // the team generation while we rotated, the just-rotated credentials are already
    // exposed to the newly removed member, so the caller sees the advanced generation
    // once the slot is released and rotates again.
    settle_rotation(&state, &service, team_id, server_id, target_generation).await;
    Some(target_generation)
}

/// Runs the SSH-key rotation phase for a provisioned server: deploy the fresh
/// `deploy`+`admin` keypairs alongside the old ones and verify them, persist them
/// to the blob (the crash-safe point, done *before* the purge), then purge the
/// old keys. Re-reads the server itself rather than taking it as an argument, so it
/// works the same whether it runs first (fresh path) or after the tunnel reconcile
/// (resume path). Errors propagate to the caller, which records the failure; the
/// generation is not advanced here.
async fn run_ssh_rotation<F>(
    state: &AppState,
    service: &ServerService,
    team_id: &str,
    server_id: &str,
    cancel: &CancellationToken,
    on_event: &mut F,
) -> std::result::Result<(), ServerError>
where
    F: FnMut(ProvisioningEvent),
{
    let server = service.get_server(team_id, server_id).await?;

    // Resume cleanup. A prior run that persisted new keys but was interrupted
    // before (or during) its purge left crash anchors: the public halves of the
    // keys it still owes the host a removal of. Purge those FIRST, connecting with
    // the current (already-deployed, verified) admin key, so a retry can never
    // orphan a removed member's old keys (they must never be re-derived from the
    // now-rotated keys). Only once they are gone is the anchor overwritten by the
    // fresh rotation below; a failure here aborts before that overwrite, so the
    // anchored keys survive to the next retry.
    let stale_managed = server.previous_managed_public.clone();
    let stale_admin = server.previous_admin_public.clone();
    if stale_managed.is_some() || stale_admin.is_some() {
        provisioning::key_rotation::purge_old_keys(
            &state.db,
            &server,
            stale_managed.as_deref().unwrap_or_default(),
            stale_admin.as_deref().unwrap_or_default(),
            cancel,
            on_event,
        )
        .await?;
    }

    // Capture the CURRENT keys to revoke BEFORE they are replaced, so the purge
    // removes exactly these (and never a concurrent peer's freshly-added new key).
    let current_managed_public = server.managed_public_key.clone().unwrap_or_default();
    let current_admin_public = server.admin_public_key.clone().unwrap_or_default();

    // Deploy the new keys alongside the old ones and verify them.
    let keys =
        provisioning::key_rotation::deploy_new_keys(&state.db, &server, cancel, on_event).await?;

    // Persist the verified new keys, and anchor the keys they must purge, BEFORE
    // the purge, so a crash leaves the blob holding a key that still authenticates
    // (no lockout) and a retry still knows which old keys to remove (no orphan).
    let blob_update = service
        .persist_rotated_keys(
            team_id,
            server_id,
            current_managed_public.clone(),
            current_admin_public.clone(),
            keys,
        )
        .await?;
    log_unsynchronized(broadcast_and_notify(state, team_id, Some(blob_update)).await);

    // Re-fetch the server so the purge connects with the now-persisted new key.
    let server = service.get_server(team_id, server_id).await?;
    provisioning::key_rotation::purge_old_keys(
        &state.db,
        &server,
        &current_managed_public,
        &current_admin_public,
        cancel,
        on_event,
    )
    .await
}

/// Rotates the **bootstrap (root) key** of an unprovisioned cloud server, Phase D.
/// Connects as root directly on port 22 (the host isn't hardened yet) with the OLD
/// bootstrap key, deploys a fresh root key alongside it and verifies it, persists
/// it to the blob (the crash-safe point, done *before* the purge, so `provision()`
/// and the purge always have a connectable key), purges the old root key, then
/// cleans up the provider-side registered key (best-effort). Re-reads the server
/// itself so it works the same whether it runs alone or after a tunnel teardown.
/// Errors propagate to the caller, which records the failure; the generation is not
/// advanced here.
async fn rotate_bootstrap_phase<F>(
    state: &AppState,
    service: &ServerService,
    team_id: &str,
    server_id: &str,
    cancel: &CancellationToken,
    on_event: &mut F,
) -> std::result::Result<(), ServerError>
where
    F: FnMut(ProvisioningEvent),
{
    let server = service.get_server(team_id, server_id).await?;

    // Resume cleanup. A prior run that persisted a new key but was interrupted
    // before (or during) its purge left a crash anchor: the public half of the key
    // it still owes the host a removal of. Purge that key FIRST, connecting with
    // the current (already-deployed, verified) key, so a retry can never orphan a
    // removed member's old root key (it must never be re-derived from the now-
    // rotated `initial_private_key`). Only once it is gone is the anchor overwritten
    // by the fresh rotation below; a failure here aborts before that overwrite, so
    // the anchored key survives to the next retry.
    if let Some(stale_public) = server.previous_initial_public.clone() {
        provisioning::bootstrap_rotation::purge_old_bootstrap_key(
            &state.db,
            &server,
            &stale_public,
            cancel,
            on_event,
        )
        .await?;
    }

    // Fresh rotation of the current bootstrap key. Capture its public half (the key
    // to purge) before it is replaced.
    let current_private = server.initial_private_key.clone().ok_or_else(|| {
        ServerError::Validation("server has no bootstrap key to rotate".to_string())
    })?;
    let current_public = crate::infra::ssh::public_key_from_private(&current_private)?;

    // Deploy the new root key alongside the old one and verify it authenticates.
    let new = provisioning::bootstrap_rotation::deploy_new_bootstrap_key(
        &state.db, &server, cancel, on_event,
    )
    .await?;

    // Persist the verified new key, and anchor the key it must purge, BEFORE the
    // purge, so a crash leaves the blob holding a connectable key (no lockout) and a
    // retry still knows which old key to remove (no orphan).
    let blob_update = service
        .persist_rotated_bootstrap(
            team_id,
            server_id,
            current_public.clone(),
            new.private_openssh,
        )
        .await?;
    log_unsynchronized(broadcast_and_notify(state, team_id, Some(blob_update)).await);

    // Re-fetch the server so the purge connects with the now-persisted new key.
    let server = service.get_server(team_id, server_id).await?;
    provisioning::bootstrap_rotation::purge_old_bootstrap_key(
        &state.db,
        &server,
        &current_public,
        cancel,
        on_event,
    )
    .await?;

    // Best-effort provider hygiene: register the new key, swap provider_ssh_key_id,
    // delete the old registered key. Non-fatal, the host is already secured.
    match service
        .rotate_provider_bootstrap_key(team_id, server_id, &new.public_openssh)
        .await
    {
        Ok(Some(blob_update)) => {
            log_unsynchronized(broadcast_and_notify(state, team_id, Some(blob_update)).await)
        }
        Ok(None) => {}
        Err(e) => {
            log::warn!("[Rotation] Server {server_id} provider bootstrap-key cleanup failed: {e}")
        }
    }
    Ok(())
}

/// Advances a server to `target_generation` (clearing the in-progress/error hints
/// and the tunnel crash-anchor) and broadcasts it, the single settle point shared
/// by the provisioned and the unprovisioned (tunnel / bootstrap) rotation paths. A
/// member removal that advanced the team generation during the rotation is left to
/// the caller, which re-reads the generation once the slot is released.
async fn settle_rotation(
    state: &AppState,
    service: &ServerService,
    team_id: &str,
    server_id: &str,
    target_generation: u64,
) {
    match service
        .complete_rotation(team_id, server_id, target_generation)
        .await
    {
        Ok((needs_rerun, blob_update)) => {
            log_unsynchronized(broadcast_and_notify(state, team_id, Some(blob_update)).await);
            if !needs_rerun {
                log::info!("[Rotation] Server {server_id} rotated");
            }
        }
        Err(e) => {
            // The cutover succeeded but recording it failed (transient blob error).
            // Surface it as a retryable failure (clears the in-progress spinner and
            // broadcasts a re-trigger) instead of leaving the server stuck; the
            // crash anchor, if any, drives the idempotent reconcile on retry.
            log::warn!("[Rotation] Server {server_id} rotated but completing state failed: {e}");
            mark_rotation_failed(state, service, team_id, server_id, &e.to_string()).await;
        }
    }
}

/// Rotates a tunneled, provisioned server's Cloudflare connector token in the
/// anti-lockout order (see [`crate::domain::servers::provisioning::tunnel_rotation`]):
/// create a replacement tunnel → persist it (capturing the old as the crash anchor)
/// → swap the on-target connector (detached) → confirm the new connector is live →
/// repoint DNS → verify through the new tunnel → delete the old tunnel. The old
/// tunnel is destroyed only after a fresh `connect_via` through the new one
/// succeeds, so a failure anywhere leaves the server reachable (or resumable).
///
/// When the blob shows a prior cutover was interrupted (`previous_tunnel_id` set),
/// it reconciles from the live Cloudflare state instead of minting a third tunnel.
async fn rotate_tunnel_phase<F>(
    state: &AppState,
    service: &ServerService,
    team_id: &str,
    server_id: &str,
    target_generation: u64,
    cancel: &CancellationToken,
    on_event: &mut F,
) -> std::result::Result<(), ServerError>
where
    F: FnMut(ProvisioningEvent),
{
    use crate::domain::integrations::providers::cloudflare;
    use provisioning::tunnel_rotation;

    // A device that cannot run cloudflared can neither swap nor verify the tunnel;
    // no-op out BEFORE any Cloudflare create or on-target change so a capable
    // device resumes cleanly (the server stays exposed/retryable).
    if !crate::infra::paths::cloudflared_binary_path()
        .map(|p| p.exists())
        .unwrap_or(false)
    {
        return Err(ServerError::Validation(
            "cloudflared binary not found; cannot rotate the tunnel".to_string(),
        ));
    }

    // Re-read the server inside the phase (its SSH keys were just persisted); the
    // connection is routed by the stable hostname, so a slightly stale tunnel id
    // never affects reachability.
    let server = service.get_server(team_id, server_id).await?;
    let tunnel = server
        .tunnel
        .as_ref()
        .ok_or_else(|| ServerError::Validation("server has no tunnel".to_string()))?;
    let creds = service
        .cloudflare_creds_for_tunnel(team_id, server_id)
        .await?;
    let zone_id = tunnel.zone_id.clone();
    let ssh_subdomain = tunnel.ssh_subdomain.clone();
    let ssh_hostname = tunnel.ssh_hostname();
    let dns_record_id = tunnel.dns_record_id.clone().ok_or_else(|| {
        ServerError::Validation("tunnel has no DNS record to repoint".to_string())
    })?;
    let run_id = uuid::Uuid::new_v4().to_string();

    // RESUME-RECONCILE: a prior cutover was interrupted after the new tunnel was
    // persisted. Decide from the live Cloudflare connector state, repointing DNS
    // (a server-access-free op) to whichever tunnel currently has a connector.
    if let Some(previous_tunnel_id) = tunnel.previous_tunnel_id.clone() {
        let new_id = tunnel
            .tunnel_id
            .clone()
            .ok_or_else(|| ServerError::Validation("tunnel has no id".to_string()))?;

        if cloudflare::tunnel_has_active_connection(&creds, &new_id).await? {
            // Host already swapped to the new tunnel; just finish the cutover.
            cloudflare::repoint_tunnel_dns(
                &creds,
                &zone_id,
                &dns_record_id,
                &ssh_subdomain,
                &new_id,
            )
            .await?;
            tunnel_rotation::verify_tunnel(&state.db, &server, cancel).await?;
            best_effort_delete_old_tunnel(&creds, &previous_tunnel_id, &new_id).await;
            return Ok(());
        }

        if cloudflare::tunnel_has_active_connection(&creds, &previous_tunnel_id).await? {
            // Host rolled back to the old connector; repoint DNS back so it stays
            // reachable, then re-run the swap to the persisted new tunnel.
            cloudflare::repoint_tunnel_dns(
                &creds,
                &zone_id,
                &dns_record_id,
                &ssh_subdomain,
                &previous_tunnel_id,
            )
            .await?;
            let new_token = tunnel.tunnel_token.clone().unwrap_or_default();
            let old_token = tunnel.previous_tunnel_token.clone().unwrap_or_default();
            tunnel_rotation::swap_connector_detached(
                &state.db, &server, &new_token, &old_token, &run_id, on_event,
            )
            .await?;
            tunnel_rotation::await_new_connector(&creds, &new_id, cancel, on_event).await?;
            cloudflare::repoint_tunnel_dns(
                &creds,
                &zone_id,
                &dns_record_id,
                &ssh_subdomain,
                &new_id,
            )
            .await?;
            tunnel_rotation::verify_tunnel(&state.db, &server, cancel).await?;
            best_effort_delete_old_tunnel(&creds, &previous_tunnel_id, &new_id).await;
            return Ok(());
        }

        return Err(ServerError::Validation(
            "the tunnel connector is offline on both the old and new tunnel; reach the server via the provider console and reprovision".to_string(),
        ));
    }

    // FRESH CUTOVER, driven step-by-step by the canonical anti-lockout plan so the
    // ordering lives in one place and a failed step (the `?` short-circuits) never
    // reaches a later, destructive one.
    let old_tunnel_id = tunnel.tunnel_id.clone();
    let old_token = tunnel.tunnel_token.clone().unwrap_or_default();
    let mut replacement: Option<cloudflare::ReplacementTunnel> = None;

    for step in tunnel_rotation::tunnel_rotation_steps() {
        use tunnel_rotation::TunnelRotationStep as Step;
        match step {
            Step::CreateNewTunnel => {
                // Additive, the old tunnel keeps serving until the cutover.
                on_event(ProvisioningEvent::Progress(
                    "Creating the replacement Cloudflare tunnel…".to_string(),
                ));
                replacement = Some(
                    cloudflare::create_replacement_tunnel(
                        &creds,
                        &server.name,
                        target_generation,
                        &ssh_hostname,
                    )
                    .await?,
                );
            }
            Step::PersistNewTunnel => {
                // Crash anchor: old ids/token → previous_*, new ones take over.
                let new = replacement_ref(&replacement)?;
                let blob_update = service
                    .persist_rotated_tunnel(
                        team_id,
                        server_id,
                        new.tunnel_id.clone(),
                        new.tunnel_token.clone(),
                    )
                    .await?;
                log_unsynchronized(broadcast_and_notify(state, team_id, Some(blob_update)).await);
            }
            Step::SwapConnector => {
                // Detached; the session dies when the old connector stops (expected).
                let new = replacement_ref(&replacement)?;
                tunnel_rotation::swap_connector_detached(
                    &state.db,
                    &server,
                    &new.tunnel_token,
                    &old_token,
                    &run_id,
                    on_event,
                )
                .await?;
            }
            Step::AwaitNewConnector => {
                // Confirm the new connector registered before moving any traffic.
                let new = replacement_ref(&replacement)?;
                tunnel_rotation::await_new_connector(&creds, &new.tunnel_id, cancel, on_event)
                    .await?;
            }
            Step::RepointDns => {
                // The security-critical cutover.
                let new = replacement_ref(&replacement)?;
                on_event(ProvisioningEvent::Progress(
                    "Repointing the tunnel hostname to the new tunnel…".to_string(),
                ));
                cloudflare::repoint_tunnel_dns(
                    &creds,
                    &zone_id,
                    &dns_record_id,
                    &ssh_subdomain,
                    &new.tunnel_id,
                )
                .await?;
            }
            Step::VerifyNewTunnel => {
                // Prove the full new path before destroying anything.
                tunnel_rotation::verify_tunnel(&state.db, &server, cancel).await?;
            }
            Step::DeleteOldTunnel => {
                // Best-effort; fully invalidates the old connector token.
                if let Some(old_id) = &old_tunnel_id {
                    let new = replacement_ref(&replacement)?;
                    best_effort_delete_old_tunnel(&creds, old_id, &new.tunnel_id).await;
                }
            }
        }
    }

    Ok(())
}

/// Borrows the replacement tunnel created by the `CreateNewTunnel` step. The step
/// order guarantees it is present by the time any later step runs; the error is a
/// defensive guard, never expected to fire.
fn replacement_ref(
    replacement: &Option<crate::domain::integrations::providers::cloudflare::ReplacementTunnel>,
) -> std::result::Result<
    &crate::domain::integrations::providers::cloudflare::ReplacementTunnel,
    ServerError,
> {
    replacement.as_ref().ok_or_else(|| {
        ServerError::Validation("internal: replacement tunnel not created".to_string())
    })
}

/// Best-effort deletion of a rotated-out tunnel, guarded against ever deleting
/// what is now the live tunnel (a concurrent merge could converge `tunnel_id` back
/// onto `old_id`). A failure never un-settles the rotation, once DNS points at the
/// new tunnel, no traffic reaches the old one, so a lingering old tunnel is
/// security-neutral until it is reaped.
async fn best_effort_delete_old_tunnel(
    creds: &crate::domain::integrations::credentials::IntegrationCredentials,
    old_id: &str,
    current_id: &str,
) {
    use crate::domain::integrations::providers::cloudflare;
    if old_id == current_id {
        return;
    }
    if let Err(e) = cloudflare::delete_tunnel_by_id(creds, old_id).await {
        log::warn!("[Rotation] Best-effort old tunnel deletion failed for {old_id}: {e}");
    }
}

/// Logs a team blob no peer can fetch where returning the error would hide the failure
/// being reported, or abort credential work that must finish: stopping a rotation
/// would leave the exposed credentials in place.
fn log_unsynchronized(result: crate::error::Result<()>) {
    if let Err(e) = result {
        log::error!("[Sync] {e}");
    }
}

/// Records a failed rotation (retryable) in the blob and broadcasts it.
async fn mark_rotation_failed(
    state: &AppState,
    service: &ServerService,
    team_id: &str,
    server_id: &str,
    error: &str,
) {
    match service
        .fail_rotation(team_id, server_id, error.to_string())
        .await
    {
        Ok(blob_update) => {
            log_unsynchronized(broadcast_and_notify(state, team_id, Some(blob_update)).await)
        }
        Err(e) => log::warn!("[Rotation] Failed to flag server {server_id} as failed: {e}"),
    }
}

/// Retries the SSH-key rotation for a server that previously failed (or is still
/// pending), the manual counterpart to the automatic post-removal trigger.
#[tauri::command]
#[specta::specta]
pub async fn retry_server_rotation(
    server_id: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<()> {
    let team_id = require_current_team_id(&state).await?;
    let secret_key = identity::service::require_private_key()?;
    spawn_rotation(&app, team_id, secret_key, server_id);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_failing_generation_read_is_retried_until_it_succeeds() {
        let attempts = std::cell::Cell::new(0);
        let generation = read_until_found(|| {
            attempts.set(attempts.get() + 1);
            let failed = attempts.get() < 3;
            async move { if failed { Read::Failed } else { Read::Found(4) } }
        })
        .await;
        // Two failures in a row still end with the generation that decides the next run.
        assert_eq!(generation, Some(4));
        assert_eq!(attempts.get(), 3);
    }

    #[tokio::test(start_paused = true)]
    async fn a_generation_read_stops_at_once_when_the_team_is_gone() {
        let attempts = std::cell::Cell::new(0);
        let started = tokio::time::Instant::now();
        let generation = read_until_found(|| {
            attempts.set(attempts.get() + 1);
            async { Read::<u64>::Gone }
        })
        .await;
        assert_eq!(generation, None);
        assert_eq!(attempts.get(), 1);
        assert_eq!(started.elapsed(), std::time::Duration::ZERO);
    }

    #[tokio::test(start_paused = true)]
    async fn a_failing_generation_read_gives_up_after_its_horizon() {
        let started = tokio::time::Instant::now();
        assert_eq!(
            read_until_found(|| async { Read::<u64>::Failed }).await,
            None
        );
        assert_eq!(started.elapsed(), READ_RETRY_HORIZON);
    }

    #[test]
    fn a_missing_team_reads_as_gone_and_any_other_error_as_a_failure() {
        use crate::domain::teams::error::TeamError;
        assert_eq!(generation_read(&Ok(5)), Read::Found(5));
        assert_eq!(
            generation_read(&Err(ServerError::Team(TeamError::NotFound("team".into())))),
            Read::Gone
        );
        assert_eq!(
            generation_read(&Err(ServerError::InvalidInput("unreadable".into()))),
            Read::Failed
        );
    }

    #[test]
    fn a_rotation_runs_again_only_past_its_target_generation() {
        assert!(runs_again(Some(4), 3));
        assert!(!runs_again(Some(3), 3));
        assert!(!runs_again(None, 3));
    }

    fn empty_runs() -> ProvisioningRuns {
        ProvisioningRuns::default()
    }

    #[test]
    fn register_rejects_concurrent_run_for_same_server() {
        let runs = empty_runs();

        // First run registers and occupies the slot.
        let (guard, _token) =
            ProvisioningGuard::register(&runs, "server-1").expect("first run should register");
        assert!(runs.lock().contains_key("server-1"));

        // A second run for the same server while the first is in flight is rejected.
        let second = ProvisioningGuard::register(&runs, "server-1");
        assert!(
            second.is_err(),
            "re-entry for the same server must be rejected"
        );

        // A different server is unaffected.
        let (_guard2, _token2) =
            ProvisioningGuard::register(&runs, "server-2").expect("other server should register");

        // Dropping the first guard frees its slot, allowing a later run.
        drop(guard);
        assert!(!runs.lock().contains_key("server-1"));
        let (_guard3, _token3) = ProvisioningGuard::register(&runs, "server-1")
            .expect("slot should be free after the first guard drops");
    }

    #[test]
    fn register_token_shares_cancellation_with_stored_token() {
        let runs = empty_runs();
        let (_guard, token) =
            ProvisioningGuard::register(&runs, "server-1").expect("run should register");

        // Cancelling via the stored token (as `cancel_provisioning` does) cancels
        // the token handed to the runner, they share one cancellation source.
        runs.lock()
            .get("server-1")
            .expect("token stored")
            .cancel
            .cancel();
        assert!(token.is_cancelled());
    }

    #[test]
    fn a_rotation_waits_behind_another_run_but_never_behind_a_rotation() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        let runs = empty_runs();
        let started = Arc::new(AtomicUsize::new(0));
        let restart = || {
            let started = started.clone();
            move || {
                started.fetch_add(1, Ordering::SeqCst);
            }
        };

        // Behind a rotation already in flight, nothing waits: that rotation covers the
        // server, and a failed or cancelled one must not restart itself.
        let (rotating, _token) = ProvisioningGuard::register_rotation(&runs, "server-1", restart())
            .expect("a free slot registers the rotation");
        assert!(ProvisioningGuard::register_rotation(&runs, "server-1", restart()).is_none());
        drop(rotating);
        assert_eq!(started.load(Ordering::SeqCst), 0);

        // Behind another kind of run, one restart waits and starts once it is released.
        let (held, _token) =
            ProvisioningGuard::register(&runs, "server-1").expect("first run should register");
        for _ in 0..2 {
            assert!(ProvisioningGuard::register_rotation(&runs, "server-1", restart()).is_none());
        }
        assert_eq!(
            started.load(Ordering::SeqCst),
            0,
            "nothing starts while the slot is held"
        );
        drop(held);
        assert_eq!(
            started.load(Ordering::SeqCst),
            1,
            "releasing the slot starts one waiting rotation"
        );
        assert!(!runs.lock().contains_key("server-1"));
    }
}
