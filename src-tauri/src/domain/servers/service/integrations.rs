use super::*;
use crate::domain::servers::providers::ServerCreator;

impl ServerService {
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

    /// Lists the DNS zones available to a Cloudflare integration (for choosing a
    /// tunnel's SSH hostname in the UI).
    pub async fn list_cloudflare_zones(
        &self,
        team_id: &str,
        integration_id: &str,
    ) -> Result<Vec<CloudflareZone>> {
        let decrypted = self
            .team_service
            .get_team_payload(team_id)
            .await
            .map_err(ServerError::from)?;
        let creds = Self::cloudflare_creds(&decrypted.payload, integration_id)?;
        cloudflare::list_zones(&creds)
            .await
            .map_err(ServerError::from)
    }

    /// Returns servers linked to a specific integration: created by it, or reached
    /// through a tunnel it manages.
    pub async fn get_servers_for_integration(
        &self,
        team_id: &str,
        integration_id: &str,
    ) -> Result<Vec<Server>> {
        let decrypted = self
            .team_service
            .get_team_payload(team_id)
            .await
            .map_err(ServerError::from)?;
        Ok(decrypted
            .payload
            .servers
            .into_iter()
            .filter(|s| {
                s.integration_id.as_deref() == Some(integration_id)
                    || s.tunnel_belongs_to(integration_id)
            })
            .map(Server::strip_sensitive)
            .collect())
    }

    /// Best-effort teardown of a server (and its registered SSH key) at the
    /// cloud provider.
    pub(super) async fn best_effort_provider_delete(&self, team_id: &str, server: &Server) {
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
        if let Some(key_id) = &server.provider_ssh_key_id
            && let Err(e) = provider.delete_ssh_key(&token, key_id).await
        {
            log::warn!(
                "[Servers] Best-effort SSH key deletion failed for {}: {}",
                server.id,
                e
            );
        }
    }

    /// Best-effort teardown of a server's Cloudflare tunnel and DNS record.
    pub(super) async fn best_effort_tunnel_delete(&self, team_id: &str, server: &Server) {
        let Some(tunnel) = server.tunnel.as_ref() else {
            return;
        };
        if tunnel.tunnel_id.is_none() {
            return;
        }
        let Ok(decrypted) = self.team_service.get_team_payload(team_id).await else {
            return;
        };
        let Ok(creds) = Self::cloudflare_creds(&decrypted.payload, &tunnel.integration_id) else {
            return;
        };
        if let Err(e) = cloudflare::teardown_tunnel(&creds, tunnel).await {
            log::warn!(
                "[Servers] Best-effort tunnel teardown failed for {}: {}",
                server.id,
                e
            );
        }
    }

    /// Parses the Cloudflare credentials of an integration from a decrypted
    /// payload.
    pub(super) fn cloudflare_creds(
        payload: &TeamPayload,
        integration_id: &str,
    ) -> Result<IntegrationCredentials> {
        let integration = payload
            .integrations
            .iter()
            .find(|i| i.id == integration_id)
            .ok_or_else(|| {
                ServerError::Validation(format!(
                    "Cloudflare integration {integration_id} not found"
                ))
            })?;
        serde_json::from_str(&integration.credentials)
            .map_err(|e| ServerError::Validation(format!("Failed to parse credentials: {e}")))
    }

    /// Resolves a provider implementation + token from an integration ID.
    pub(super) async fn resolve_provider(
        &self,
        team_id: &str,
        integration_id: &str,
    ) -> Result<(CloudProviderImpl, String, IntegrationType)> {
        let decrypted = self
            .team_service
            .get_team_payload(team_id)
            .await
            .map_err(ServerError::from)?;
        providers::resolve_from_payload(&decrypted.payload, integration_id)
    }
}
