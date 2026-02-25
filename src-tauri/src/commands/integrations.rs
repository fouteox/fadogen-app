//! Tauri commands for integration management.

use crate::AppState;
use crate::commands::teams::{maybe_broadcast, require_current_team_id, service_with_key};
use crate::domain::integrations::credentials::IntegrationCredentials;
use crate::domain::integrations::model::{
    IntegrationCapability, IntegrationType, ProviderInfo, ServerStrategy,
};
use crate::domain::integrations::service::IntegrationService;
use crate::domain::teams::model::Integration;
use crate::error::Result;
use tauri::State;

fn integration_service(state: &AppState) -> Result<IntegrationService> {
    Ok(IntegrationService::new(service_with_key(state)?))
}

#[tauri::command]
#[specta::specta]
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
#[specta::specta]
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
#[specta::specta]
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
#[specta::specta]
pub async fn list_integrations(state: State<'_, AppState>) -> Result<Vec<Integration>> {
    let team_id = require_current_team_id(&state).await?;
    Ok(integration_service(&state)?
        .list_integrations(&team_id)
        .await?)
}

#[tauri::command]
#[specta::specta]
pub async fn validate_integration_credentials(
    provider: IntegrationType,
    credentials: IntegrationCredentials,
) -> Result<()> {
    crate::domain::integrations::validation::validate_credentials(provider, credentials, false)
        .await?;
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn get_provider_capabilities(provider: IntegrationType) -> Vec<IntegrationCapability> {
    provider.capabilities().to_vec()
}

#[tauri::command]
#[specta::specta]
pub fn get_providers() -> Vec<ProviderInfo> {
    IntegrationType::ALL
        .iter()
        .map(|t| t.into_provider_info())
        .collect()
}

#[tauri::command]
#[specta::specta]
pub fn list_vps_provider_types() -> Vec<IntegrationType> {
    IntegrationType::ALL
        .iter()
        .filter(|t| {
            t.capabilities()
                .contains(&IntegrationCapability::VpsProvider)
        })
        .copied()
        .collect()
}
