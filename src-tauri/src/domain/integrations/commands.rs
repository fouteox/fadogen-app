//! Tauri commands for integration management.

use super::credentials::IntegrationCredentials;
use super::model::{IntegrationType, ServerStrategy};
use super::service::IntegrationService;
use crate::domain::teams::commands::{maybe_broadcast, require_current_team_id, service_with_key};
use crate::domain::teams::model::Integration;
use crate::error::Result;
use crate::AppState;
use tauri::State;

fn integration_service(state: &AppState) -> Result<IntegrationService> {
    Ok(IntegrationService::new(service_with_key(state)?))
}

#[tauri::command]
pub async fn add_integration(
    provider: IntegrationType,
    credentials: IntegrationCredentials,
    state: State<'_, AppState>,
) -> Result<Integration> {
    let team_id = require_current_team_id(&state).await?;
    let (integration, blob_update) = integration_service(&state)?
        .add_integration(&team_id, provider, credentials)
        .await?;

    maybe_broadcast(&state, &team_id, Some(blob_update)).await;
    Ok(integration)
}

#[tauri::command]
pub async fn update_integration(
    integration_id: String,
    provider: IntegrationType,
    credentials: IntegrationCredentials,
    state: State<'_, AppState>,
) -> Result<Integration> {
    let team_id = require_current_team_id(&state).await?;
    let (integration, blob_update) = integration_service(&state)?
        .update_integration(&team_id, &integration_id, provider, credentials)
        .await?;

    maybe_broadcast(&state, &team_id, Some(blob_update)).await;
    Ok(integration)
}

#[tauri::command]
pub async fn delete_integration(
    integration_id: String,
    server_strategy: ServerStrategy,
    state: State<'_, AppState>,
) -> Result<()> {
    let team_id = require_current_team_id(&state).await?;
    let blob_update = integration_service(&state)?
        .delete_integration(&team_id, &integration_id, server_strategy)
        .await?;

    maybe_broadcast(&state, &team_id, Some(blob_update)).await;
    Ok(())
}

#[tauri::command]
pub async fn list_integrations(state: State<'_, AppState>) -> Result<Vec<Integration>> {
    let team_id = require_current_team_id(&state).await?;
    integration_service(&state)?
        .list_integrations(&team_id)
        .await
}

#[tauri::command]
pub async fn validate_integration_credentials(
    provider: IntegrationType,
    credentials: IntegrationCredentials,
) -> Result<()> {
    super::validation::validate_credentials(provider, credentials, false).await?;
    Ok(())
}
