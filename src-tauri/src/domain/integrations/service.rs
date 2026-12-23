//! Integration business logic service.

use super::credentials::IntegrationCredentials;
use super::error::{self, Result};
use super::model::{IntegrationCapability, IntegrationType, ServerStrategy};
use super::validation;
use crate::domain::servers::providers;
use crate::domain::teams::error::TeamError;
use crate::domain::teams::model::{Integration, RetiredIntegration};
use crate::domain::teams::service::{BlobUpdate, TeamService};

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
        let validated = validation::validate_credentials(provider, credentials).await?;
        let creds_json = validated.to_json()?;

        let id = uuid::Uuid::new_v4().to_string();
        let now = crate::infra::now_rfc3339();

        self.team_service
            .mutate_as_admin_within_growth_budget(team_id, move |payload, _| {
                // Born at the current generation: a token added now was never seen
                // by any already-removed member, so it is not exposed.
                let integration = Integration {
                    id,
                    provider,
                    credentials: creds_json,
                    created_at: now,
                    rotated_generation: payload.rotation_generation,
                    rotation: None,
                };
                payload.integrations.push(integration.clone());
                Ok(integration)
            })
            .await
            .map_err(error::from_team_error)
    }

    /// Updates an existing integration.
    /// Validates credentials, then mutates the blob.
    pub async fn update_integration(
        &self,
        team_id: &str,
        integration_id: &str,
        provider: IntegrationType,
        credentials: IntegrationCredentials,
    ) -> Result<(Integration, BlobUpdate)> {
        let validated = validation::validate_credentials(provider, credentials).await?;
        let creds_json = validated.to_json()?;

        let iid = integration_id.to_string();

        self.team_service
            .mutate_as_admin(team_id, move |payload, _| {
                let generation = payload.rotation_generation;
                let integration = payload
                    .integrations
                    .iter_mut()
                    .find(|i| i.id == iid)
                    .ok_or_else(|| {
                        TeamError::InvalidInput(format!("Integration {} not found", iid))
                    })?;
                // Only a genuine re-issue settles an exposed token (re-saving the
                // SAME credentials must not clear a pending rotation).
                integration.record_reissue(creds_json, generation);
                Ok(integration.clone())
            })
            .await
            .map_err(error::from_team_error)
    }

    /// Deletes an integration and handles linked servers atomically in a single blob
    /// mutation. Refused while a server is reached through a tunnel of the
    /// integration: nothing else could rotate that tunnel, withdraw its sites or
    /// remove it at Cloudflare.
    pub async fn delete_integration(
        &self,
        team_id: &str,
        integration_id: &str,
        server_strategy: ServerStrategy,
    ) -> Result<BlobUpdate> {
        // Best-effort cloud provider deletion before blob mutation
        if matches!(server_strategy, ServerStrategy::Delete) {
            self.best_effort_delete_provider_servers(team_id, integration_id)
                .await;
        }

        let iid = integration_id.to_string();

        let ((), blob_update) = self
            .team_service
            .mutate_as_admin(team_id, move |payload, _| {
                if payload.servers.iter().any(|s| s.tunnel_belongs_to(&iid)) {
                    return Err(TeamError::InvalidInput(
                        "Delete the servers reached through a tunnel of this integration first"
                            .to_string(),
                    ));
                }

                // Handle linked servers
                match server_strategy {
                    ServerStrategy::Delete => {
                        payload
                            .servers
                            .retain(|s| s.integration_id.as_deref() != Some(&iid));
                    }
                    ServerStrategy::Detach => {
                        for server in &mut payload.servers {
                            if server.integration_id.as_deref() == Some(&iid) {
                                server.integration_id = None;
                            }
                        }
                    }
                    ServerStrategy::None => {}
                }

                // Delete the integration, keeping the provenance of a VPS credential, whose
                // theft an incident may name once no server carries it.
                let Some(position) = payload.integrations.iter().position(|i| i.id == iid) else {
                    return Err(TeamError::InvalidInput(format!(
                        "Integration {} not found",
                        iid
                    )));
                };
                let deleted = payload.integrations.remove(position);
                if deleted
                    .provider
                    .capabilities()
                    .contains(&IntegrationCapability::VpsProvider)
                    && !payload
                        .retired_integrations
                        .iter()
                        .any(|retired| retired.id == deleted.id)
                {
                    payload.retired_integrations.push(RetiredIntegration {
                        id: deleted.id,
                        provider: deleted.provider,
                    });
                }
                Ok(())
            })
            .await
            .map_err(error::from_team_error)?;

        Ok(blob_update)
    }

    /// Lists all integrations for a team (from decrypted blob). Credentials are
    /// stripped before crossing to the frontend, the provider API token is the
    /// most damaging exposed secret and the UI never needs it.
    pub async fn list_integrations(&self, team_id: &str) -> Result<Vec<Integration>> {
        let decrypted = self
            .team_service
            .get_team_payload(team_id)
            .await
            .map_err(error::from_team_error)?;
        Ok(decrypted
            .payload
            .integrations
            .into_iter()
            .map(Integration::strip_sensitive)
            .collect())
    }

    // =========================================================================
    // PRIVATE HELPERS
    // =========================================================================

    /// Best-effort deletion of all provider-managed servers linked to an integration.
    async fn best_effort_delete_provider_servers(&self, team_id: &str, integration_id: &str) {
        let Ok(decrypted) = self.team_service.get_team_payload(team_id).await else {
            return;
        };

        let Ok((provider, token, _)) =
            providers::resolve_from_payload(&decrypted.payload, integration_id)
        else {
            return;
        };

        for server in &decrypted.payload.servers {
            if server.integration_id.as_deref() != Some(integration_id) {
                continue;
            }
            let Some(pid) = &server.provider_server_id else {
                continue;
            };
            if let Err(e) = provider.delete_server(&token, pid).await {
                log::warn!(
                    "[Integrations] Best-effort provider deletion failed for server {}: {}",
                    server.id,
                    e
                );
            }
        }
    }
}
