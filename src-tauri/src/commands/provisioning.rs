//! Tauri commands for VPS provisioning.

use tauri::State;
use tokio_util::sync::CancellationToken;

use crate::AppState;
use crate::commands::teams::{broadcast_and_notify, require_current_team_id, service_with_key};
use crate::domain::servers::provisioning::{self, model::ProvisioningEvent};
use crate::domain::servers::service::ServerService;
use crate::domain::teams::model::ServerStatus;
use crate::error::Result;
use crate::shared::constants::events;
use crate::shared::events as ev;

/// Provisions a server: installs the Ansible runtime + roles on the target,
/// always creates the dedicated `deploy` user with the server's managed key,
/// hardens the server, then records the managed user. Progress and logs stream
/// via `provisioning:progress` / `provisioning:log` events.
#[tauri::command]
#[specta::specta]
pub async fn provision_server(server_id: String, state: State<'_, AppState>) -> Result<()> {
    let team_id = require_current_team_id(&state).await?;
    let service = ServerService::new(service_with_key(&state)?);

    // Reflect the in-flight state in the blob so the UI and peers see it.
    let blob_update = service
        .set_server_status(&team_id, &server_id, ServerStatus::Provisioning)
        .await?;
    broadcast_and_notify(&state, &team_id, Some(blob_update)).await;

    // Materialize the Cloudflare tunnel (create it via the API) if one was
    // requested but not yet created. Done here, while the initial credentials
    // still work, so the connector token is ready before the playbooks run.
    match service
        .materialize_tunnel_if_needed(&team_id, &server_id)
        .await
    {
        Ok(Some(blob_update)) => broadcast_and_notify(&state, &team_id, Some(blob_update)).await,
        Ok(None) => {}
        Err(e) => {
            if let Ok(blob_update) = service
                .set_server_status(&team_id, &server_id, ServerStatus::Failed)
                .await
            {
                broadcast_and_notify(&state, &team_id, Some(blob_update)).await;
            }
            return Err(e.into());
        }
    }

    let server = service.get_server(&team_id, &server_id).await?;

    let cancel = CancellationToken::new();
    state
        .provisioning
        .write()
        .await
        .insert(server_id.clone(), cancel.clone());

    let emitter = state.emitter.clone();
    let event_server_id = server_id.clone();
    let result = provisioning::service::provision(server, cancel, move |event| match event {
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

    state.provisioning.write().await.remove(&server_id);

    let managed_username = match result {
        Ok(username) => username,
        Err(e) => {
            // Surface the failure in the blob; the server can be provisioned again.
            if let Ok(blob_update) = service
                .set_server_status(&team_id, &server_id, ServerStatus::Failed)
                .await
            {
                broadcast_and_notify(&state, &team_id, Some(blob_update)).await;
            }
            return Err(e.into());
        }
    };

    // Commit on success: future operations connect as the managed user via the
    // dedicated managed key (root login and password auth are now disabled).
    let blob_update = service
        .mark_provisioned(&team_id, &server_id, managed_username)
        .await?;
    broadcast_and_notify(&state, &team_id, Some(blob_update)).await;

    Ok(())
}

/// Cancels an in-flight provisioning run for `server_id`, if any.
#[tauri::command]
#[specta::specta]
pub async fn cancel_provisioning(server_id: String, state: State<'_, AppState>) -> Result<()> {
    if let Some(token) = state.provisioning.read().await.get(&server_id) {
        token.cancel();
    }
    Ok(())
}
