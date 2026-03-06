//! Server business logic service.

use super::model::{
    AddCustomServerParams, AddProviderServerParams, CreateServerParams, ServerRegion, ServerSize,
};
use super::providers::{self, CloudProviderImpl};
use crate::domain::integrations::error::{self, Result};
use crate::domain::integrations::model::IntegrationType;
use crate::domain::teams::model::{Server, ServerStatus};
use crate::domain::teams::service::{BlobUpdate, TeamService};

/// Service for server CRUD operations.
/// All mutations go through the encrypted team blob.
pub struct ServerService {
    team_service: TeamService,
}

impl ServerService {
    pub fn new(team_service: TeamService) -> Self {
        Self { team_service }
    }

    /// Lists all servers for a team (sensitive fields stripped).
    pub async fn list_servers(&self, team_id: &str) -> Result<Vec<Server>> {
        let decrypted = self
            .team_service
            .get_team_payload(team_id)
            .await
            .map_err(error::from_team_error)?;
        Ok(decrypted
            .payload
            .servers
            .into_iter()
            .map(strip_sensitive)
            .collect())
    }

    /// Adds a custom SSH server (no cloud provider).
    pub async fn add_custom_server(
        &self,
        team_id: &str,
        params: AddCustomServerParams,
    ) -> Result<(Server, BlobUpdate)> {
        self.team_service
            .mutate_as_admin(team_id, move |payload, _| {
                let server = Server {
                    id: uuid::Uuid::new_v4().to_string(),
                    name: params.name,
                    provider: None,
                    ip: params.ip,
                    status: ServerStatus::Ready,
                    provider_server_id: None,
                    integration_id: None,
                    username: Some(params.username.unwrap_or_else(|| "root".to_string())),
                    port: Some(params.port.unwrap_or(22)),
                    password: params.password,
                    sudo_password: params.sudo_password,
                    ssh_private_key: None,
                    ssh_public_key: None,
                    architecture: None,
                    created_at: crate::infra::now_rfc3339(),
                };
                payload.servers.push(server.clone());
                Ok(strip_sensitive(server))
            })
            .await
            .map_err(error::from_team_error)
    }

    /// Adds a server via a cloud provider API.
    pub async fn add_provider_server(
        &self,
        team_id: &str,
        params: AddProviderServerParams,
    ) -> Result<(Server, BlobUpdate)> {
        let (provider, token, int_type) = self
            .resolve_provider(team_id, &params.integration_id)
            .await?;

        let image = provider.get_latest_debian_image(&token).await?;

        let info = provider
            .create_server(CreateServerParams {
                token,
                name: params.name.clone(),
                region_slug: params.region_slug,
                size_slug: params.size_slug,
                image,
                ssh_key_id: None,
            })
            .await?;

        let ip = info.public_ipv4.clone().unwrap_or_default();
        let status = if ip.is_empty() {
            ServerStatus::WaitingForIp
        } else {
            ServerStatus::Ready
        };

        let provider_server_id = info.provider_id;
        let iid = params.integration_id;
        let name = params.name;

        self.team_service
            .mutate_as_admin(team_id, move |payload, _| {
                let server = Server {
                    id: uuid::Uuid::new_v4().to_string(),
                    name,
                    provider: Some(int_type),
                    ip,
                    status,
                    provider_server_id: Some(provider_server_id),
                    integration_id: Some(iid),
                    username: Some("root".to_string()),
                    port: Some(22),
                    password: None,
                    sudo_password: None,
                    ssh_private_key: None,
                    ssh_public_key: None,
                    architecture: None,
                    created_at: crate::infra::now_rfc3339(),
                };
                payload.servers.push(server.clone());
                Ok(strip_sensitive(server))
            })
            .await
            .map_err(error::from_team_error)
    }

    /// Deletes a server (and from the cloud provider if applicable, best-effort).
    pub async fn delete_server(&self, team_id: &str, server_id: &str) -> Result<BlobUpdate> {
        let decrypted = self
            .team_service
            .get_team_payload(team_id)
            .await
            .map_err(error::from_team_error)?;
        if let Some(srv) = decrypted.payload.servers.iter().find(|s| s.id == server_id) {
            self.best_effort_provider_delete(team_id, srv).await;
        }

        let sid = server_id.to_string();
        let ((), blob_update) = self
            .team_service
            .mutate_as_admin(team_id, move |payload, _| {
                let before = payload.servers.len();
                payload.servers.retain(|s| s.id != sid);
                if payload.servers.len() == before {
                    return Err(crate::domain::teams::error::TeamError::InvalidInput(
                        format!("Server {} not found", sid),
                    ));
                }
                Ok(())
            })
            .await
            .map_err(error::from_team_error)?;

        Ok(blob_update)
    }

    /// Lists regions for a provider integration.
    pub async fn list_regions(
        &self,
        team_id: &str,
        integration_id: &str,
    ) -> Result<Vec<ServerRegion>> {
        let (provider, token, _) = self.resolve_provider(team_id, integration_id).await?;
        provider.list_regions(&token).await
    }

    /// Lists sizes for a provider integration.
    pub async fn list_sizes(&self, team_id: &str, integration_id: &str) -> Result<Vec<ServerSize>> {
        let (provider, token, _) = self.resolve_provider(team_id, integration_id).await?;
        provider.list_sizes(&token).await
    }

    /// Returns servers linked to a specific integration.
    pub async fn get_servers_for_integration(
        &self,
        team_id: &str,
        integration_id: &str,
    ) -> Result<Vec<Server>> {
        let decrypted = self
            .team_service
            .get_team_payload(team_id)
            .await
            .map_err(error::from_team_error)?;
        Ok(decrypted
            .payload
            .servers
            .into_iter()
            .filter(|s| s.integration_id.as_deref() == Some(integration_id))
            .map(strip_sensitive)
            .collect())
    }

    // =========================================================================
    // PRIVATE HELPERS
    // =========================================================================

    /// Best-effort deletion of a server from its cloud provider.
    async fn best_effort_provider_delete(&self, team_id: &str, server: &Server) {
        let (Some(iid), Some(pid)) = (&server.integration_id, &server.provider_server_id) else {
            return;
        };
        let Ok((provider, token, _)) = self.resolve_provider(team_id, iid).await else {
            return;
        };
        if let Err(e) = provider.delete_server(&token, pid).await {
            log::warn!(
                "[Servers] Best-effort provider deletion failed for {}: {}",
                server.id,
                e
            );
        }
    }

    /// Resolves a provider implementation + token from an integration ID.
    async fn resolve_provider(
        &self,
        team_id: &str,
        integration_id: &str,
    ) -> Result<(CloudProviderImpl, String, IntegrationType)> {
        let decrypted = self
            .team_service
            .get_team_payload(team_id)
            .await
            .map_err(error::from_team_error)?;
        providers::resolve_from_payload(&decrypted.payload, integration_id)
    }
}

/// Strips sensitive fields before returning to the frontend.
fn strip_sensitive(mut server: Server) -> Server {
    server.password = None;
    server.sudo_password = None;
    server.ssh_private_key = None;
    server.ssh_public_key = None;
    server
}
