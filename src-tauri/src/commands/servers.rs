//! Tauri commands for server management.

use crate::AppState;
use crate::commands::teams::{
    broadcast_and_notify, maybe_broadcast, require_current_team_id, service_with_key,
};
use crate::domain::integrations::providers::cloudflare::CloudflareZone;
use crate::domain::servers::model::{
    AddCustomServerParams, AddProviderServerParams, ServerRegion, ServerSize,
};
use crate::domain::servers::provisioning;
use crate::domain::servers::service::ServerService;
use crate::domain::teams::model::Server;
use crate::error::Result;
use crate::infra::ssh::{self, SshAgentIdentity};
use tauri::State;

fn server_service(state: &AppState) -> Result<ServerService> {
    Ok(ServerService::new(service_with_key(state)?))
}

/// Lists the public-key identities held by the local SSH agent, for selecting
/// the initial credential of a manual server. Returns an empty list when no
/// agent is reachable (e.g. not running) so the UI can fall back to a password.
#[tauri::command]
#[specta::specta]
pub async fn list_ssh_agent_identities() -> Result<Vec<SshAgentIdentity>> {
    match ssh::list_agent_identities().await {
        Ok(identities) => Ok(identities),
        Err(e) => {
            log::debug!("[Servers] SSH agent not available: {e}");
            Ok(Vec::new())
        }
    }
}

#[tauri::command]
#[specta::specta]
pub async fn list_servers(state: State<'_, AppState>) -> Result<Vec<Server>> {
    let team_id = require_current_team_id(&state).await?;
    Ok(server_service(&state)?.list_servers(&team_id).await?)
}

#[tauri::command]
#[specta::specta]
pub async fn add_custom_server(
    params: AddCustomServerParams,
    state: State<'_, AppState>,
) -> Result<Server> {
    let team_id = require_current_team_id(&state).await?;

    // Reachability + auth + sudo are validated before persisting, so a server
    // with bad credentials never lands in the list.
    provisioning::service::verify_custom_server(&params).await?;

    let (server, blob_update) = server_service(&state)?
        .add_custom_server(&team_id, params)
        .await?;

    maybe_broadcast(&state, &team_id, Some(blob_update)).await?;
    Ok(server)
}

#[tauri::command]
#[specta::specta]
pub async fn add_provider_server(
    params: AddProviderServerParams,
    state: State<'_, AppState>,
) -> Result<Server> {
    let team_id = require_current_team_id(&state).await?;
    let (server, blob_update) = server_service(&state)?
        .add_provider_server(&team_id, params)
        .await?;

    maybe_broadcast(&state, &team_id, Some(blob_update)).await?;
    Ok(server)
}

/// Polls the cloud provider for a pending server's IP and persists it once
/// assigned. Returns the (possibly updated) server; the frontend calls this on
/// an interval while the server is `WaitingForIp`.
#[tauri::command]
#[specta::specta]
pub async fn refresh_server_ip(server_id: String, state: State<'_, AppState>) -> Result<Server> {
    let team_id = require_current_team_id(&state).await?;
    let (server, blob_update) = server_service(&state)?
        .resolve_server_ip(&team_id, &server_id)
        .await?;

    // Notify locally (not just peers): a newly assigned IP makes an exposed cloud
    // server reachable, so the local `team:blob-updated` listener must re-drive its
    // pending bootstrap-key rotation (Phase D) — `servers_needing_rotation` gates
    // such servers on having an IP.
    broadcast_and_notify(&state, &team_id, blob_update).await?;
    Ok(server)
}

#[tauri::command]
#[specta::specta]
pub async fn delete_server(server_id: String, state: State<'_, AppState>) -> Result<()> {
    let team_id = require_current_team_id(&state).await?;
    let blob_update = server_service(&state)?
        .delete_server(&team_id, &server_id)
        .await?;

    // Drop this device's pinned host key so no orphan row is left behind.
    if let Err(e) =
        crate::domain::servers::provisioning::known_hosts::forget(&state.db, &server_id).await
    {
        log::warn!("[Servers] Failed to forget host key for {server_id}: {e}");
    }

    maybe_broadcast(&state, &team_id, Some(blob_update)).await?;
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn rename_server(
    server_id: String,
    name: String,
    state: State<'_, AppState>,
) -> Result<()> {
    let team_id = require_current_team_id(&state).await?;
    let blob_update = server_service(&state)?
        .rename_server(&team_id, &server_id, name)
        .await?;

    maybe_broadcast(&state, &team_id, Some(blob_update)).await?;
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn list_server_regions(
    integration_id: String,
    state: State<'_, AppState>,
) -> Result<Vec<ServerRegion>> {
    let team_id = require_current_team_id(&state).await?;
    Ok(server_service(&state)?
        .list_regions(&team_id, &integration_id)
        .await?)
}

#[tauri::command]
#[specta::specta]
pub async fn list_server_sizes(
    integration_id: String,
    state: State<'_, AppState>,
) -> Result<Vec<ServerSize>> {
    let team_id = require_current_team_id(&state).await?;
    Ok(server_service(&state)?
        .list_sizes(&team_id, &integration_id)
        .await?)
}

#[tauri::command]
#[specta::specta]
pub async fn get_servers_for_integration(
    integration_id: String,
    state: State<'_, AppState>,
) -> Result<Vec<Server>> {
    let team_id = require_current_team_id(&state).await?;
    Ok(server_service(&state)?
        .get_servers_for_integration(&team_id, &integration_id)
        .await?)
}

/// Lists the DNS zones of a Cloudflare integration, for choosing the SSH
/// hostname's zone when enabling a tunnel.
#[tauri::command]
#[specta::specta]
pub async fn list_cloudflare_zones(
    integration_id: String,
    state: State<'_, AppState>,
) -> Result<Vec<CloudflareZone>> {
    let team_id = require_current_team_id(&state).await?;
    Ok(server_service(&state)?
        .list_cloudflare_zones(&team_id, &integration_id)
        .await?)
}
