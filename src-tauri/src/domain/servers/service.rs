//! Server business logic service.

use super::model::{
    AddCustomServerParams, AddProviderServerParams, CreateServerParams, ServerRegion, ServerSize,
};
use super::providers::{self, CloudProviderImpl};
use crate::domain::integrations::credentials::IntegrationCredentials;
use crate::domain::integrations::model::IntegrationType;
use crate::domain::integrations::providers::cloudflare::{self, CloudflareZone};
use crate::domain::servers::error::{Result, ServerError};
use crate::domain::teams::envelope::TeamPayload;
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
            .map_err(ServerError::from)?;
        Ok(decrypted
            .payload
            .servers
            .into_iter()
            .map(Server::strip_sensitive)
            .collect())
    }

    /// Adds a custom SSH server (no cloud provider).
    pub async fn add_custom_server(
        &self,
        team_id: &str,
        params: AddCustomServerParams,
    ) -> Result<(Server, BlobUpdate)> {
        let AddCustomServerParams {
            name,
            ip,
            username,
            port,
            password,
            sudo_password,
            agent_public_key,
            tunnel,
        } = params;

        // Two dedicated app keypairs generated now so every server owns them;
        // both are deployed to the target at provisioning. `managed` is the
        // docker-only `deploy` identity; `admin` is the key-only passwordless-
        // sudo management identity.
        let managed = crate::infra::ssh::generate_ed25519_keypair()?;
        let admin = crate::infra::ssh::generate_ed25519_keypair()?;
        // Desired tunnel config (materialized via the Cloudflare API at the
        // start of provisioning); token/ids stay `None` until then.
        let tunnel = tunnel.map(|t| crate::domain::teams::model::ServerTunnel {
            integration_id: t.integration_id,
            zone_id: t.zone_id,
            zone_name: t.zone_name,
            ssh_subdomain: t.ssh_subdomain,
            tunnel_id: None,
            tunnel_token: None,
            dns_record_id: None,
        });

        self.team_service
            .mutate_as_admin(team_id, move |payload, _| {
                let server = Server {
                    id: uuid::Uuid::new_v4().to_string(),
                    name,
                    provider: None,
                    ip,
                    status: ServerStatus::Ready,
                    provider_server_id: None,
                    integration_id: None,
                    provider_ssh_key_id: None,
                    username: Some(username.unwrap_or_else(|| "root".to_string())),
                    port: Some(port.unwrap_or(22)),
                    password,
                    sudo_password,
                    initial_private_key: None,
                    initial_agent_public_key: agent_public_key,
                    managed_username: None,
                    managed_private_key: Some(managed.private_openssh),
                    managed_public_key: Some(managed.public_openssh),
                    admin_private_key: Some(admin.private_openssh),
                    admin_public_key: Some(admin.public_openssh),
                    tunnel,
                    traefik_dns_providers: Vec::new(),
                    created_at: crate::infra::now_rfc3339(),
                };
                payload.servers.push(server.clone());
                Ok(server.strip_sensitive())
            })
            .await
            .map_err(ServerError::from)
    }

    /// Adds a server via a cloud provider API.
    ///
    /// Generates two fresh app keypairs: a **bootstrap** key (its public half is
    /// authorized at the provider so the first connection as root works) and a
    /// dedicated **managed** key (deployed during provisioning, used for every
    /// connection afterward). The server starts `WaitingForIp` until the provider
    /// assigns an address, then `Created`.
    pub async fn add_provider_server(
        &self,
        team_id: &str,
        params: AddProviderServerParams,
    ) -> Result<(Server, BlobUpdate)> {
        let (provider, token, int_type) = self
            .resolve_provider(team_id, &params.integration_id)
            .await?;

        let bootstrap = crate::infra::ssh::generate_ed25519_keypair()?;
        let managed = crate::infra::ssh::generate_ed25519_keypair()?;
        let admin = crate::infra::ssh::generate_ed25519_keypair()?;
        let key_name = format!("spin-{}", uuid::Uuid::new_v4().simple());
        let key_ref = provider
            .register_ssh_key(&token, &key_name, &bootstrap.public_openssh)
            .await?;

        let image = provider
            .get_latest_debian_image(&token, &params.size_slug)
            .await?;

        let info = match provider
            .create_server(CreateServerParams {
                token: token.clone(),
                name: params.name.clone(),
                region_slug: params.region_slug,
                size_slug: params.size_slug,
                image,
                ssh_key_ref: Some(key_ref.create_value),
            })
            .await
        {
            Ok(info) => info,
            Err(e) => {
                // Avoid leaking a provider-side key if creation failed.
                if let Some(key_id) = &key_ref.registered_id
                    && let Err(cleanup) = provider.delete_ssh_key(&token, key_id).await
                {
                    log::warn!("[Servers] Failed to clean up orphan SSH key: {cleanup}");
                }
                return Err(e);
            }
        };

        let ip = info.public_ipv4.clone().unwrap_or_default();
        let status = if ip.is_empty() {
            ServerStatus::WaitingForIp
        } else {
            ServerStatus::Created
        };

        let provider_server_id = info.provider_id;
        let iid = params.integration_id;
        let name = params.name;
        let registered_id = key_ref.registered_id;
        // Desired tunnel config (materialized via the Cloudflare API at the
        // start of provisioning); token/ids stay `None` until then.
        let tunnel = params
            .tunnel
            .map(|t| crate::domain::teams::model::ServerTunnel {
                integration_id: t.integration_id,
                zone_id: t.zone_id,
                zone_name: t.zone_name,
                ssh_subdomain: t.ssh_subdomain,
                tunnel_id: None,
                tunnel_token: None,
                dns_record_id: None,
            });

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
                    provider_ssh_key_id: registered_id,
                    username: Some("root".to_string()),
                    port: Some(22),
                    password: None,
                    sudo_password: None,
                    initial_private_key: Some(bootstrap.private_openssh),
                    initial_agent_public_key: None,
                    managed_username: None,
                    managed_private_key: Some(managed.private_openssh),
                    managed_public_key: Some(managed.public_openssh),
                    admin_private_key: Some(admin.private_openssh),
                    admin_public_key: Some(admin.public_openssh),
                    tunnel,
                    traefik_dns_providers: Vec::new(),
                    created_at: crate::infra::now_rfc3339(),
                };
                payload.servers.push(server.clone());
                Ok(server.strip_sensitive())
            })
            .await
            .map_err(ServerError::from)
    }

    /// Deletes a server (and from the cloud provider if applicable, best-effort).
    pub async fn delete_server(&self, team_id: &str, server_id: &str) -> Result<BlobUpdate> {
        let decrypted = self
            .team_service
            .get_team_payload(team_id)
            .await
            .map_err(ServerError::from)?;
        if let Some(srv) = decrypted.payload.servers.iter().find(|s| s.id == server_id) {
            self.best_effort_provider_delete(team_id, srv).await;
            self.best_effort_tunnel_delete(team_id, srv).await;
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
            .map_err(ServerError::from)?;

        Ok(blob_update)
    }

    /// Renames a server. The name is trimmed and must be non-empty. Returns the
    /// blob update to broadcast so peers see the new name.
    pub async fn rename_server(
        &self,
        team_id: &str,
        server_id: &str,
        name: String,
    ) -> Result<BlobUpdate> {
        let name = name.trim().to_string();
        if name.is_empty() {
            return Err(ServerError::InvalidInput(
                "Server name cannot be empty".to_string(),
            ));
        }

        let sid = server_id.to_string();
        let ((), blob_update) = self
            .team_service
            .mutate_as_admin(team_id, move |payload, _| {
                let server = payload
                    .servers
                    .iter_mut()
                    .find(|s| s.id == sid)
                    .ok_or_else(|| {
                        crate::domain::teams::error::TeamError::InvalidInput(format!(
                            "Server {sid} not found"
                        ))
                    })?;
                server.name = name;
                Ok(())
            })
            .await
            .map_err(ServerError::from)?;

        Ok(blob_update)
    }

    /// Returns a server by id with its credentials intact (for provisioning).
    pub async fn get_server(&self, team_id: &str, server_id: &str) -> Result<Server> {
        let decrypted = self
            .team_service
            .get_team_payload(team_id)
            .await
            .map_err(ServerError::from)?;
        decrypted
            .payload
            .servers
            .into_iter()
            .find(|s| s.id == server_id)
            .ok_or_else(|| ServerError::InvalidInput(format!("Server {server_id} not found")))
    }

    /// Records a successful provisioning: marks the managed user (so future
    /// operations connect via the already-stored managed key as `deploy`) and
    /// clears the now-dead first-connection secrets — hardening disables password
    /// auth and root SSH, so neither the password nor the cloud bootstrap key can
    /// reach the server anymore. The managed keypair (generated at creation) is
    /// untouched. Returns the blob update to broadcast.
    pub async fn mark_provisioned(
        &self,
        team_id: &str,
        server_id: &str,
        managed_username: String,
    ) -> Result<BlobUpdate> {
        let sid = server_id.to_string();
        let ((), blob_update) = self
            .team_service
            .mutate_as_admin(team_id, move |payload, _| {
                let server = payload
                    .servers
                    .iter_mut()
                    .find(|s| s.id == sid)
                    .ok_or_else(|| {
                        crate::domain::teams::error::TeamError::InvalidInput(format!(
                            "Server {sid} not found"
                        ))
                    })?;
                server.managed_username = Some(managed_username);
                server.status = ServerStatus::Ready;
                // Drop all now-dead first-connection secrets: hardening disables
                // password auth and root SSH (`PermitRootLogin no`), so the cloud
                // bootstrap key can no longer reach anything. Future deployment
                // ops use the managed key as `deploy`; privileged break-glass is
                // the provider/host console.
                server.password = None;
                server.initial_private_key = None;
                server.initial_agent_public_key = None;
                Ok(())
            })
            .await
            .map_err(ServerError::from)?;

        Ok(blob_update)
    }

    /// Resolves a pending cloud server's public IP from its provider.
    ///
    /// Returns the (possibly updated) server and, when the IP was newly assigned,
    /// a blob update to broadcast. A no-op for servers that already have an IP,
    /// aren't waiting, or aren't provider-backed.
    pub async fn resolve_server_ip(
        &self,
        team_id: &str,
        server_id: &str,
    ) -> Result<(Server, Option<BlobUpdate>)> {
        let server = self.get_server(team_id, server_id).await?;

        let waiting = server.status == ServerStatus::WaitingForIp && server.ip.is_empty();
        let (Some(iid), Some(pid)) = (
            server.integration_id.clone(),
            server.provider_server_id.clone(),
        ) else {
            return Ok((server.strip_sensitive(), None));
        };
        if !waiting {
            return Ok((server.strip_sensitive(), None));
        }

        let (provider, token, _) = self.resolve_provider(team_id, &iid).await?;
        let Some(ip) = provider.get_server_ip(&token, &pid).await? else {
            return Ok((server.strip_sensitive(), None));
        };

        let sid = server_id.to_string();
        let (updated, blob_update) = self
            .team_service
            .mutate_as_admin(team_id, move |payload, _| {
                let server = payload
                    .servers
                    .iter_mut()
                    .find(|s| s.id == sid)
                    .ok_or_else(|| {
                        crate::domain::teams::error::TeamError::InvalidInput(format!(
                            "Server {sid} not found"
                        ))
                    })?;
                server.ip = ip;
                server.status = ServerStatus::Created;
                Ok(server.clone().strip_sensitive())
            })
            .await
            .map_err(ServerError::from)?;

        Ok((updated, Some(blob_update)))
    }

    /// Sets a server's status, reflecting the provisioning lifecycle.
    pub async fn set_server_status(
        &self,
        team_id: &str,
        server_id: &str,
        status: ServerStatus,
    ) -> Result<BlobUpdate> {
        let sid = server_id.to_string();
        let ((), blob_update) = self
            .team_service
            .mutate_as_admin(team_id, move |payload, _| {
                let server = payload
                    .servers
                    .iter_mut()
                    .find(|s| s.id == sid)
                    .ok_or_else(|| {
                        crate::domain::teams::error::TeamError::InvalidInput(format!(
                            "Server {sid} not found"
                        ))
                    })?;
                server.status = status;
                Ok(())
            })
            .await
            .map_err(ServerError::from)?;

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

    /// Materializes a server's desired Cloudflare tunnel via the API (create
    /// tunnel + ingress + connector token + proxied DNS) and persists the
    /// ids/token. Idempotent: a no-op once a tunnel id is stored (so a retried
    /// provisioning run reuses the existing tunnel). Returns a blob update to
    /// broadcast when it materialized something.
    pub async fn materialize_tunnel_if_needed(
        &self,
        team_id: &str,
        server_id: &str,
    ) -> Result<Option<BlobUpdate>> {
        let decrypted = self
            .team_service
            .get_team_payload(team_id)
            .await
            .map_err(ServerError::from)?;
        let server = decrypted
            .payload
            .servers
            .iter()
            .find(|s| s.id == server_id)
            .ok_or_else(|| ServerError::InvalidInput(format!("Server {server_id} not found")))?;
        let Some(tunnel) = server.tunnel.as_ref() else {
            return Ok(None);
        };
        if tunnel.tunnel_id.is_some() {
            return Ok(None);
        }

        let creds = Self::cloudflare_creds(&decrypted.payload, &tunnel.integration_id)?;
        let setup = cloudflare::setup_tunnel_for_server(
            &creds,
            &server.name,
            &tunnel.zone_id,
            &tunnel.zone_name,
            &tunnel.ssh_subdomain,
        )
        .await?;

        let sid = server_id.to_string();
        let ((), blob_update) = self
            .team_service
            .mutate_as_admin(team_id, move |payload, _| {
                let server = payload
                    .servers
                    .iter_mut()
                    .find(|s| s.id == sid)
                    .ok_or_else(|| {
                        crate::domain::teams::error::TeamError::InvalidInput(format!(
                            "Server {sid} not found"
                        ))
                    })?;
                if let Some(t) = server.tunnel.as_mut() {
                    t.tunnel_id = Some(setup.tunnel_id);
                    t.tunnel_token = Some(setup.tunnel_token);
                    t.dns_record_id = Some(setup.dns_record_id);
                }
                Ok(())
            })
            .await
            .map_err(ServerError::from)?;

        Ok(Some(blob_update))
    }

    /// Resolves a DNS integration to its lego provider code and single API token
    /// (for Traefik's ACME DNS-01 challenge). Errors if the integration doesn't
    /// host DNS, or stores credentials lego can't consume as a single token.
    pub async fn dns_provider_token(
        &self,
        team_id: &str,
        integration_id: &str,
    ) -> Result<(String, String)> {
        let decrypted = self
            .team_service
            .get_team_payload(team_id)
            .await
            .map_err(ServerError::from)?;
        let integration = decrypted
            .payload
            .integrations
            .iter()
            .find(|i| i.id == integration_id)
            .ok_or_else(|| {
                ServerError::InvalidInput(format!("Integration {integration_id} not found"))
            })?;
        let lego = integration.provider.lego_dns_provider().ok_or_else(|| {
            ServerError::Validation(format!(
                "{} does not host DNS",
                integration.provider.display_name()
            ))
        })?;
        let creds: IntegrationCredentials = serde_json::from_str(&integration.credentials)
            .map_err(|e| ServerError::Validation(format!("Failed to parse credentials: {e}")))?;
        let token = match creds {
            IntegrationCredentials::BearerToken { token } => token,
            IntegrationCredentials::ApiKey { api_key } => api_key,
            IntegrationCredentials::AccessKeyAndSecret { .. } => {
                return Err(ServerError::Validation(
                    "This provider's credentials are not a single DNS API token".to_string(),
                ));
            }
        };
        Ok((lego.to_string(), token))
    }

    /// Records that `lego_code`'s DNS provider is now configured on the server's
    /// Traefik (idempotent). Returns the blob update to broadcast.
    pub async fn add_traefik_dns_provider(
        &self,
        team_id: &str,
        server_id: &str,
        lego_code: String,
    ) -> Result<BlobUpdate> {
        let sid = server_id.to_string();
        let ((), blob_update) = self
            .team_service
            .mutate_as_admin(team_id, move |payload, _| {
                let server = payload
                    .servers
                    .iter_mut()
                    .find(|s| s.id == sid)
                    .ok_or_else(|| {
                        crate::domain::teams::error::TeamError::InvalidInput(format!(
                            "Server {sid} not found"
                        ))
                    })?;
                if !server.traefik_dns_providers.contains(&lego_code) {
                    server.traefik_dns_providers.push(lego_code);
                    server.traefik_dns_providers.sort();
                }
                Ok(())
            })
            .await
            .map_err(ServerError::from)?;

        Ok(blob_update)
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
            .map_err(ServerError::from)?;
        Ok(decrypted
            .payload
            .servers
            .into_iter()
            .filter(|s| s.integration_id.as_deref() == Some(integration_id))
            .map(Server::strip_sensitive)
            .collect())
    }

    // =========================================================================
    // PRIVATE HELPERS
    // =========================================================================

    /// Best-effort teardown of a server (and its registered SSH key) at the
    /// cloud provider.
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
    async fn best_effort_tunnel_delete(&self, team_id: &str, server: &Server) {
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
    fn cloudflare_creds(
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
    async fn resolve_provider(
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
