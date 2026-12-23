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

mod guard;
mod rotation;
pub(super) use guard::ProvisioningGuard;
use rotation::spawn_rotation;
pub(crate) use rotation::{
    RotationTrigger, resume_pending_rotations, resume_team_rotations, spawn_pending_rotations,
};

/// Provisions a server: installs the Ansible runtime + roles on the target,
/// always creates the dedicated `deploy` user with the server's managed key,
/// hardens the server, then records the managed user. Progress and logs stream
/// via `provisioning:progress` / `provisioning:log` events.
#[tauri::command]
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

    let record = async |access| {
        let blob_update = service
            .set_host_access(&team_id, &server_id, access)
            .await?;
        log_unsynchronized(broadcast_and_notify(&state, &team_id, Some(blob_update)).await);
        Ok(())
    };
    let emitter = state.emitter.clone();
    let event_server_id = server_id.clone();
    let result = provisioning::service::provision(
        &state.db,
        server,
        cancel,
        record,
        move |event| match event {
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

    // A rotation that failed on the unfinished host can go through now, and the
    // update below looks for it.
    state.rotation_attempts.forget(&server_id);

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

    if result.is_ok() {
        state.rotation_attempts.forget(&server_id);
    }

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
pub async fn cancel_provisioning(server_id: String, state: State<'_, AppState>) -> Result<()> {
    if let Some(run) = state.provisioning.lock().get(&server_id) {
        run.cancel.cancel();
    }
    Ok(())
}

/// Logs a team blob no peer can fetch where returning the error would hide the failure
/// being reported, or abort credential work that must finish: stopping a rotation
/// would leave the exposed credentials in place.
fn log_unsynchronized(result: crate::error::Result<()>) {
    if let Err(e) = result {
        log::error!("[Sync] {e}");
    }
}

/// Retries the SSH-key rotation for a server that previously failed (or is still
/// pending), the manual counterpart to the automatic post-removal trigger.
#[tauri::command]
pub async fn retry_server_rotation(
    server_id: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<()> {
    let team_id = require_current_team_id(&state).await?;
    let secret_key = identity::service::require_private_key()?;
    spawn_rotation(
        &app,
        team_id,
        secret_key,
        server_id,
        RotationTrigger::Request,
    );
    Ok(())
}
