//! Integration business logic service.

use chrono::Utc;

use super::credentials::IntegrationCredentials;
use super::model::IntegrationType;
use super::validation;
use crate::domain::teams::model::Integration;
use crate::domain::teams::service::{BlobUpdate, TeamService};
use crate::error::{AppError, Result};

/// Service for integration CRUD operations.
/// All mutations go through the encrypted team blob.
pub struct IntegrationService {
    team_service: TeamService,
}

impl IntegrationService {
    pub fn new(team_service: TeamService) -> Self {
        Self { team_service }
    }

    /// Adds a new integration to a team.
    /// Validates credentials, then mutates the blob.
    pub async fn add_integration(
        &self,
        team_id: &str,
        provider: IntegrationType,
        credentials: IntegrationCredentials,
    ) -> Result<(Integration, BlobUpdate)> {
        let validated = validation::validate_credentials(provider, credentials, false).await?;
        let creds_json = validated.to_json()?;
        let provider_key = provider.as_key();

        let id = uuid::Uuid::new_v4().to_string();
        let now = Utc::now().to_rfc3339();

        self.team_service
            .mutate_as_admin(team_id, move |payload, _| {
                let integration = Integration {
                    id,
                    provider: provider_key.to_string(),
                    credentials: creds_json,
                    created_at: now,
                };
                payload.integrations.push(integration.clone());
                Ok(integration)
            })
            .await
    }

    /// Updates an existing integration.
    /// Validates credentials with is_edit=true, then mutates the blob.
    pub async fn update_integration(
        &self,
        team_id: &str,
        integration_id: &str,
        provider: IntegrationType,
        credentials: IntegrationCredentials,
    ) -> Result<(Integration, BlobUpdate)> {
        let validated = validation::validate_credentials(provider, credentials, true).await?;
        let creds_json = validated.to_json()?;

        let iid = integration_id.to_string();

        self.team_service
            .mutate_as_admin(team_id, move |payload, _| {
                let integration = payload
                    .integrations
                    .iter_mut()
                    .find(|i| i.id == iid)
                    .ok_or_else(|| {
                        AppError::IntegrationValidation(format!(
                            "Integration {} not found",
                            iid
                        ))
                    })?;
                integration.credentials = creds_json;
                Ok(integration.clone())
            })
            .await
    }

    /// Deletes an integration from a team.
    pub async fn delete_integration(
        &self,
        team_id: &str,
        integration_id: &str,
    ) -> Result<BlobUpdate> {
        let iid = integration_id.to_string();

        let ((), blob_update) = self
            .team_service
            .mutate_as_admin(team_id, move |payload, _| {
                let before = payload.integrations.len();
                payload.integrations.retain(|i| i.id != iid);
                if payload.integrations.len() == before {
                    return Err(AppError::IntegrationValidation(format!(
                        "Integration {} not found",
                        iid
                    )));
                }
                Ok(())
            })
            .await?;

        Ok(blob_update)
    }

    /// Lists all integrations for a team (from decrypted blob).
    pub async fn list_integrations(&self, team_id: &str) -> Result<Vec<Integration>> {
        let decrypted = self.team_service.get_team_payload(team_id).await?;
        Ok(decrypted.payload.integrations)
    }
}
