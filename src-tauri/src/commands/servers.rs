//! Tauri commands for server management.

use crate::AppState;
use crate::commands::teams::{maybe_broadcast, require_current_team_id, service_with_key};
use crate::domain::servers::model::{
    AddCustomServerParams, AddProviderServerParams, ServerRegion, ServerSize,
};
use crate::domain::servers::service::ServerService;
use crate::domain::teams::model::Server;
use crate::error::Result;
use tauri::State;

fn server_service(state: &AppState) -> Result<ServerService> {
    Ok(ServerService::new(service_with_key(state)?))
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
    let (server, blob_update) = server_service(&state)?
        .add_custom_server(&team_id, params)
        .await?;

    maybe_broadcast(&state, &team_id, Some(blob_update)).await;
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

    maybe_broadcast(&state, &team_id, Some(blob_update)).await;
    Ok(server)
}

#[tauri::command]
#[specta::specta]
pub async fn delete_server(server_id: String, state: State<'_, AppState>) -> Result<()> {
    let team_id = require_current_team_id(&state).await?;
    let blob_update = server_service(&state)?
        .delete_server(&team_id, &server_id)
        .await?;

    maybe_broadcast(&state, &team_id, Some(blob_update)).await;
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
