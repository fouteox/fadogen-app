//! Server business logic service.

use super::model::{
    AddCustomServerParams, AddProviderServerParams, CreateServerParams, ServerRegion, ServerSize,
};
use super::providers::{self, CloudProviderImpl};
use crate::domain::integrations::credentials::IntegrationCredentials;
use crate::domain::integrations::model::IntegrationType;
use crate::domain::integrations::providers::cloudflare::{self, CloudflareZone};
use crate::domain::servers::error::{Result, ServerError};
use crate::domain::servers::provisioning::key_rotation::RotatedKeys;
use crate::domain::teams::envelope::TeamPayload;
use crate::domain::teams::model::{Server, ServerStatus};
use crate::domain::teams::service::{BlobUpdate, TeamService};

fn find_server(servers: Vec<Server>, server_id: &str) -> Result<Server> {
    servers
        .into_iter()
        .find(|s| s.id == server_id)
        .ok_or_else(|| ServerError::InvalidInput(format!("Server {server_id} not found")))
}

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
        // unprivileged rootless-Podman `deploy` identity; `admin` is the
        // key-only passwordless-sudo management identity.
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
            previous_tunnel_id: None,
            previous_tunnel_token: None,
        });

        self.team_service
            .mutate_as_admin_within_growth_budget(team_id, move |payload, _| {
                let server = Server {
                    id: uuid::Uuid::new_v4().to_string(),
                    name,
                    provider: None,
                    ip,
                    status: ServerStatus::Ready,
                    provider_server_id: None,
                    integration_id: None,
                    provisioning_integration_id: None,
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
                    dns_providers: Vec::new(),
                    // Born at the current generation: keys minted now were never
                    // seen by an already-removed member, so the server isn't exposed.
                    rotated_generation: payload.rotation_generation,
                    rotation_in_progress: false,
                    rotation_error: None,
                    previous_initial_public: None,
                    previous_managed_public: None,
                    previous_admin_public: None,
                    rotation: None,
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
        // Both checked before the provider creates anything: once the server
        // exists, it is recorded below whatever the size of the team blob, and a
        // refusal of the blob write would leave it billed and untracked.
        let decrypted = self
            .team_service
            .get_team_payload(team_id)
            .await
            .map_err(ServerError::from)?;
        if !decrypted.is_admin {
            return Err(crate::domain::teams::error::TeamError::NotAdmin(
                "Add a server".to_string(),
            )
            .into());
        }
        self.team_service
            .ensure_within_growth_budget(team_id)
            .await
            .map_err(ServerError::from)?;
        let (provider, token, int_type) =
            providers::resolve_from_payload(&decrypted.payload, &params.integration_id)?;

        let bootstrap = crate::infra::ssh::generate_ed25519_keypair()?;
        let managed = crate::infra::ssh::generate_ed25519_keypair()?;
        let admin = crate::infra::ssh::generate_ed25519_keypair()?;
        let key_name = format!("fadogen-{}", uuid::Uuid::new_v4().simple());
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
                previous_tunnel_id: None,
                previous_tunnel_token: None,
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
                    integration_id: Some(iid.clone()),
                    provisioning_integration_id: Some(iid),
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
                    dns_providers: Vec::new(),
                    // Born at the current generation (see add_custom_server).
                    rotated_generation: payload.rotation_generation,
                    rotation_in_progress: false,
                    rotation_error: None,
                    previous_initial_public: None,
                    previous_managed_public: None,
                    previous_admin_public: None,
                    rotation: None,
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

        let sid = server_id.to_string();
        let ((), blob_update) = self
            .team_service
            .mutate_as_admin(team_id, move |payload, _| {
                if payload
                    .deployment_sites
                    .iter()
                    .any(|site| site.server_id == sid && !site.removed)
                {
                    return Err(crate::domain::teams::error::TeamError::InvalidInput(
                        "Remove the server's deployment sites before deleting it".into(),
                    ));
                }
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

        if let Some(srv) = decrypted.payload.servers.iter().find(|s| s.id == server_id) {
            self.best_effort_provider_delete(team_id, srv).await;
            self.best_effort_tunnel_delete(team_id, srv).await;
        }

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
        find_server(decrypted.payload.servers, server_id)
    }

    /// Like [`Self::get_server`], but refuses a non-admin identity for `action`
    /// before the caller acts on the host: the blob write that would refuse it
    /// comes only after the host has changed.
    pub async fn get_server_for_admin(
        &self,
        team_id: &str,
        server_id: &str,
        action: &str,
    ) -> Result<Server> {
        let decrypted = self
            .team_service
            .get_team_payload(team_id)
            .await
            .map_err(ServerError::from)?;
        if !decrypted.is_admin {
            return Err(
                crate::domain::teams::error::TeamError::NotAdmin(action.to_string()).into(),
            );
        }
        find_server(decrypted.payload.servers, server_id)
    }

    /// Records a successful provisioning: marks the managed user (so future
    /// operations connect via the already-stored managed key as `deploy`) and
    /// clears the now-dead first-connection secrets, hardening disables password
    /// auth and root SSH, so neither the password, the cloud bootstrap key, nor
    /// the sudo password can reach the server anymore (the privileged `admin`
    /// identity is key-only, passwordless sudo). Clearing `sudo_password` here is
    /// also what keeps a later member removal from re-exposing it: a provisioned
    /// server no longer carries it (Phase D). The managed keypair (generated at
    /// creation) is untouched. Returns the blob update to broadcast.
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
                // the provider/host console. `sudo_password` is dropped too: the
                // privileged `admin` user is key-only with passwordless sudo, so
                // the app never needs it again, and dropping it keeps a later
                // removal from re-exposing it (Phase D).
                server.password = None;
                server.sudo_password = None;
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

    /// Records that a DNS-01 token for `credential` is deposited on the
    /// server, once: registering it again after a token replacement leaves the
    /// list as is.
    pub async fn register_dns01_credential(
        &self,
        team_id: &str,
        server_id: &str,
        credential: crate::domain::dns01::provider::Dns01Credential,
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
                if !server.dns_providers.contains(&credential) {
                    server.dns_providers.push(credential);
                }
                Ok(())
            })
            .await
            .map_err(ServerError::from)?;

        Ok(blob_update)
    }

    /// Ids of servers still exposed at the current generation that a background
    /// rotation task must (re)run for: every **provisioned** server (SSH keys +,
    /// if tunneled, the connector token rotate over the network), an
    /// **unprovisioned server whose tunnel is materialized** (its live connector
    /// token must be torn down), and an **unprovisioned cloud server whose
    /// bootstrap key is still exposed** (its root key must be rotated against the
    /// host, only once it has an IP to reach). An unprovisioned server with
    /// nothing deployed on a host/edge (a manual server, or a cloud one already
    /// hardened) is rotated in-blob at removal/merge and never appears here, and a
    /// server mid-provisioning is skipped so the task never races the run.
    pub async fn servers_needing_rotation(&self, team_id: &str) -> Result<Vec<String>> {
        let decrypted = self
            .team_service
            .get_team_payload(team_id)
            .await
            .map_err(ServerError::from)?;
        let generation = decrypted.payload.rotation_generation;
        Ok(decrypted
            .payload
            .servers
            .into_iter()
            .filter(|s| {
                s.is_exposed(generation)
                    && s.status != ServerStatus::Provisioning
                    && (s.is_provisioned()
                        || s.has_materialized_tunnel()
                        || (s.has_exposed_bootstrap() && !s.ip.is_empty()))
            })
            .map(|s| s.id)
            .collect())
    }

    /// Returns the team's current rotation generation (the value a starting SSH
    /// rotation targets), so the caller can later tell whether a removal advanced
    /// it mid-rotation.
    pub async fn rotation_generation(&self, team_id: &str) -> Result<u64> {
        let decrypted = self
            .team_service
            .get_team_payload(team_id)
            .await
            .map_err(ServerError::from)?;
        Ok(decrypted.payload.rotation_generation)
    }

    /// Flags that a device is now running this server's SSH-key rotation
    /// (surfaced as `InProgress`), clearing any prior failure. Returns the blob
    /// update to broadcast.
    pub async fn mark_rotation_in_progress(
        &self,
        team_id: &str,
        server_id: &str,
    ) -> Result<BlobUpdate> {
        self.update_server(team_id, server_id, |server| {
            server.rotation_in_progress = true;
            server.rotation_error = None;
        })
        .await
    }

    /// Records a failed rotation (retryable): keeps the server exposed (its
    /// generation is not advanced) and stores the error for the guide. Returns the
    /// blob update to broadcast.
    pub async fn fail_rotation(
        &self,
        team_id: &str,
        server_id: &str,
        error: String,
    ) -> Result<BlobUpdate> {
        self.update_server(team_id, server_id, |server| {
            server.rotation_in_progress = false;
            server.rotation_error = Some(error);
        })
        .await
    }

    /// Persists freshly deployed-and-verified SSH keypairs into the blob while the
    /// rotation is still in progress (the old keys are purged from the server
    /// next). Persisting the new keys *before* the purge is what keeps a crash
    /// safe: the server only ever drops the old key once the blob already holds a
    /// working new one, so management is never locked out. It also **anchors** the
    /// old public keys it must still purge (`old_managed_public`/`old_admin_public`),
    /// so an interrupted purge is recovered, and never orphans a removed member's
    /// old keys, on a retry, which must not re-derive "old" from the now-rotated
    /// keys. The generation is not advanced yet. Returns the blob update.
    pub async fn persist_rotated_keys(
        &self,
        team_id: &str,
        server_id: &str,
        old_managed_public: String,
        old_admin_public: String,
        keys: RotatedKeys,
    ) -> Result<BlobUpdate> {
        self.update_server(team_id, server_id, |server| {
            server.previous_managed_public = Some(old_managed_public);
            server.previous_admin_public = Some(old_admin_public);
            server.managed_private_key = Some(keys.managed_private_key);
            server.managed_public_key = Some(keys.managed_public_key);
            server.admin_private_key = Some(keys.admin_private_key);
            server.admin_public_key = Some(keys.admin_public_key);
            server.rotation_in_progress = true;
            server.rotation_error = None;
        })
        .await
    }

    /// Persists a freshly deployed-and-verified **bootstrap** (root) keypair's
    /// private half into an unprovisioned cloud server's `initial_private_key`
    /// while the rotation is still in progress (the old root key is purged from the
    /// host next). Like [`Self::persist_rotated_keys`], persisting *before* the
    /// purge is what keeps a crash safe: the blob only ever drops the old root key
    /// once it already holds a working new one, so `provision()` (which reads
    /// `initial_private_key`) and the purge step always have a connectable key,
    /// never a lockout. The generation is not advanced yet. Returns the blob update.
    pub async fn persist_rotated_bootstrap(
        &self,
        team_id: &str,
        server_id: &str,
        old_public_key: String,
        new_private_key: String,
    ) -> Result<BlobUpdate> {
        self.update_server(team_id, server_id, |server| {
            // Anchor the public half of the key this run must still purge BEFORE
            // overwriting the private key, otherwise the original key would be
            // unrecoverable on a retry and an interrupted purge would orphan a
            // removed member's root key on the host forever. Cleared on settle.
            server.previous_initial_public = Some(old_public_key);
            server.initial_private_key = Some(new_private_key);
            server.rotation_in_progress = true;
            server.rotation_error = None;
        })
        .await
    }

    /// Best-effort provider-side cleanup after a bootstrap-key rotation: registers
    /// the new bootstrap public key at the cloud provider, swaps the server's
    /// `provider_ssh_key_id` to it, then deletes the old registered key. A no-op
    /// (returns `None`) for a server with no registered key, a manual server, or
    /// Linode, which inlines the raw key at creation rather than registering it.
    /// Failures are non-fatal and surface as `Err` for the caller to log: the
    /// host-side rotation already revoked the old root key, which is the actual
    /// revocation; the registered key is a public value kept only for teardown
    /// hygiene. Returns the blob update when `provider_ssh_key_id` changed.
    pub async fn rotate_provider_bootstrap_key(
        &self,
        team_id: &str,
        server_id: &str,
        new_public_key: &str,
    ) -> Result<Option<BlobUpdate>> {
        let server = self.get_server(team_id, server_id).await?;
        let (Some(integration_id), Some(old_key_id)) = (
            server.integration_id.clone(),
            server.provider_ssh_key_id.clone(),
        ) else {
            return Ok(None);
        };

        let (provider, token, _) = self.resolve_provider(team_id, &integration_id).await?;
        let key_name = format!("fadogen-{}", uuid::Uuid::new_v4().simple());
        let key_ref = provider
            .register_ssh_key(&token, &key_name, new_public_key)
            .await?;
        let Some(new_key_id) = key_ref.registered_id else {
            return Ok(None);
        };

        let nid = new_key_id.clone();
        let blob_update = self
            .update_server(team_id, server_id, move |server| {
                server.provider_ssh_key_id = Some(nid);
            })
            .await?;

        // The new key is now tracked in the blob, so the old one can be removed.
        if let Err(e) = provider.delete_ssh_key(&token, &old_key_id).await {
            log::warn!("[Rotation] Failed to delete old provider SSH key {old_key_id}: {e}");
        }
        Ok(Some(blob_update))
    }

    /// Completes a rotation by advancing the server to `target_generation` (the
    /// generation observed when the rotation started) and clearing the in-progress
    /// / error hints. Returns `(needs_rerun, blob_update)`: `needs_rerun` is true
    /// when a member removal advanced the team generation *during* the rotation, so
    /// the just-deployed keys are already exposed to the newly removed member and a
    /// fresh rotation must run, the generation comparison replaces an explicit
    /// compare-and-set.
    pub async fn complete_rotation(
        &self,
        team_id: &str,
        server_id: &str,
        target_generation: u64,
    ) -> Result<(bool, BlobUpdate)> {
        let sid = server_id.to_string();
        self.team_service
            .mutate_as_admin(team_id, move |payload, _| {
                let needs_rerun = payload.rotation_generation > target_generation;
                let server = payload
                    .servers
                    .iter_mut()
                    .find(|s| s.id == sid)
                    .ok_or_else(|| {
                        crate::domain::teams::error::TeamError::InvalidInput(format!(
                            "Server {sid} not found"
                        ))
                    })?;
                // Advance monotonically: a concurrent removal + in-blob regeneration
                // may already have settled this server to a *higher* generation, and
                // writing the (now stale) target back would regress it from settled
                // to exposed.
                server.rotated_generation = server.rotated_generation.max(target_generation);
                server.rotation_in_progress = false;
                server.rotation_error = None;
                // The cutover is done; drop the crash anchors of the replaced
                // tunnel (harmless for a non-tunneled server) and of the rotated
                // bootstrap key (harmless for a non-cloud / provisioned server).
                if let Some(tunnel) = server.tunnel.as_mut() {
                    tunnel.previous_tunnel_id = None;
                    tunnel.previous_tunnel_token = None;
                }
                server.previous_initial_public = None;
                server.previous_managed_public = None;
                server.previous_admin_public = None;
                Ok(needs_rerun)
            })
            .await
            .map_err(ServerError::from)
    }

    /// Applies `mutate` to the server `server_id` under the admin blob lock and
    /// returns the blob update, the shared body of the rotation-state setters.
    async fn update_server(
        &self,
        team_id: &str,
        server_id: &str,
        mutate: impl FnOnce(&mut Server) + Send,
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
                mutate(server);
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

    /// Resolves the Cloudflare credentials that own a server's tunnel (via the
    /// tunnel's `integration_id`), the token a tunnel rotation needs. Errors if
    /// the server has no tunnel or the credentials can't be parsed, so a missing
    /// or invalid Cloudflare token fails the rotation cleanly (retry once the token
    /// is re-pasted) instead of panicking.
    pub async fn cloudflare_creds_for_tunnel(
        &self,
        team_id: &str,
        server_id: &str,
    ) -> Result<IntegrationCredentials> {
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
        let tunnel = server
            .tunnel
            .as_ref()
            .ok_or_else(|| ServerError::Validation("server has no tunnel".to_string()))?;
        Self::cloudflare_creds(&decrypted.payload, &tunnel.integration_id)
    }

    /// Persists a freshly created replacement tunnel into the blob, the **crash
    /// anchor** of a tunnel-token rotation: the current (old) `tunnel_id`/
    /// `tunnel_token` are captured into `previous_*`, the new ones take their place,
    /// `dns_record_id` is kept (the same record is repointed in place), and the
    /// generation is **not** advanced (the cutover isn't done). A resuming admin
    /// sees `previous_tunnel_id.is_some()` and finishes the cutover deterministically
    /// instead of minting a third tunnel. Returns the blob update to broadcast.
    pub async fn persist_rotated_tunnel(
        &self,
        team_id: &str,
        server_id: &str,
        new_tunnel_id: String,
        new_tunnel_token: String,
    ) -> Result<BlobUpdate> {
        self.update_server(team_id, server_id, move |server| {
            if let Some(tunnel) = server.tunnel.as_mut() {
                tunnel.previous_tunnel_id = tunnel.tunnel_id.take();
                tunnel.previous_tunnel_token = tunnel.tunnel_token.take();
                tunnel.tunnel_id = Some(new_tunnel_id);
                tunnel.tunnel_token = Some(new_tunnel_token);
            }
            server.rotation_in_progress = true;
            server.rotation_error = None;
        })
        .await
    }

    /// Tears down a server's materialized tunnel (the CF tunnel **and** its DNS
    /// record), clears the materialized ids/token from the blob, and **settles the
    /// server** to the current generation, all of the blob mutation atomically
    /// under one lock. The desired tunnel config is kept so the next provisioning
    /// re-materializes a fresh tunnel born at the current generation. Used to rotate
    /// the exposed token of an **unprovisioned** tunneled server (no host to
    /// redeploy a connector on).
    ///
    /// Settling to the generation read *inside the lock* (rather than one captured
    /// before the slow CF teardown) is what makes a concurrent member removal during
    /// the teardown safe: the token is already dead, and once the tunnel is cleared
    /// the server is a plain unprovisioned, tunnel-less one that the in-blob
    /// regeneration path settles on any future removal. The CF teardown error is
    /// propagated so a failure leaves the token live and the rotation retryable.
    pub async fn dematerialize_tunnel(&self, team_id: &str, server_id: &str) -> Result<BlobUpdate> {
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
        let tunnel = server
            .tunnel
            .clone()
            .ok_or_else(|| ServerError::Validation("server has no tunnel".to_string()))?;

        if tunnel.tunnel_id.is_some() {
            let creds = Self::cloudflare_creds(&decrypted.payload, &tunnel.integration_id)?;
            cloudflare::teardown_tunnel(&creds, &tunnel)
                .await
                .map_err(ServerError::from)?;
        }

        let sid = server_id.to_string();
        let ((), blob_update) = self
            .team_service
            .mutate_as_admin(team_id, move |payload, _| {
                let generation = payload.rotation_generation;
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
                    t.tunnel_id = None;
                    t.tunnel_token = None;
                    t.dns_record_id = None;
                    t.previous_tunnel_id = None;
                    t.previous_tunnel_token = None;
                }
                // Settle to the generation observed under this lock; the token is
                // dead, so any concurrent removal is covered (monotonic guard).
                server.rotated_generation = server.rotated_generation.max(generation);
                server.rotation_in_progress = false;
                server.rotation_error = None;
                Ok(())
            })
            .await
            .map_err(ServerError::from)?;
        Ok(blob_update)
    }

    /// Tears down a server's materialized tunnel at Cloudflare (the tunnel **and**
    /// its DNS record) and clears the materialized ids/token in the blob, but does
    /// **not** settle the generation, unlike [`Self::dematerialize_tunnel`]. Used by
    /// the bootstrap-rotation path for a half-provisioned **cloud** server that
    /// also materialized a tunnel: the bootstrap key and the tunnel token are torn
    /// down together and settled once, by the caller, at the rotation's target
    /// generation (so a removal advancing the generation mid-rotation re-runs the
    /// whole thing, never marking the server settled while a just-removed member
    /// still holds the freshly deployed root key). The CF teardown error is
    /// propagated so a failure leaves the token live and the rotation retryable.
    pub async fn teardown_materialized_tunnel(
        &self,
        team_id: &str,
        server_id: &str,
    ) -> Result<BlobUpdate> {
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
        let tunnel = server
            .tunnel
            .clone()
            .ok_or_else(|| ServerError::Validation("server has no tunnel".to_string()))?;

        if tunnel.tunnel_id.is_some() {
            let creds = Self::cloudflare_creds(&decrypted.payload, &tunnel.integration_id)?;
            cloudflare::teardown_tunnel(&creds, &tunnel)
                .await
                .map_err(ServerError::from)?;
        }

        self.update_server(team_id, server_id, |server| {
            if let Some(t) = server.tunnel.as_mut() {
                t.tunnel_id = None;
                t.tunnel_token = None;
                t.dns_record_id = None;
                t.previous_tunnel_id = None;
                t.previous_tunnel_token = None;
            }
            server.rotation_in_progress = true;
            server.rotation_error = None;
        })
        .await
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

#[cfg(test)]
mod tunnel_rotation_tests {
    use super::*;
    use crate::domain::identity::service::derive_public_key;
    use crate::domain::integrations::model::IntegrationType;
    use crate::domain::teams::crypto;
    use crate::domain::teams::model::{Server, ServerTunnel};
    use sqlx::sqlite::SqlitePoolOptions;

    /// Spins up a fresh on-disk SQLite team, returning the temp dir (kept alive so
    /// the db file survives), the pool, the team id, and the admin secret key.
    async fn setup() -> (tempfile::TempDir, sqlx::SqlitePool, String, String) {
        let dir = tempfile::tempdir().expect("temp dir");
        let db_path = dir.path().join("fadogen-test.sqlite");
        let url = format!("sqlite:{}?mode=rwc", db_path.display());
        let pool = SqlitePoolOptions::new()
            .max_connections(5)
            .connect(&url)
            .await
            .expect("connect temp sqlite");
        sqlx::migrate!().run(&pool).await.expect("run migrations");

        let secret = crypto::test_helpers::generate_secret_key();
        let creator_pk = derive_public_key(&secret).expect("derive public key");
        let team_id = uuid::Uuid::new_v4().to_string();
        let mut tx = pool.begin().await.unwrap();
        let creator_sk = TeamService::signing_keypair_from_secret(&secret).expect("signing key");
        TeamService::create_team_in_tx(
            &mut tx,
            &team_id,
            "t",
            None,
            &creator_pk,
            "creator",
            &creator_sk,
        )
        .await
        .expect("create team");
        tx.commit().await.unwrap();

        (dir, pool, team_id, secret)
    }

    fn tunneled_server(
        id: &str,
        provisioned: bool,
        rotated_generation: u64,
        materialized: bool,
    ) -> Server {
        Server {
            id: id.to_string(),
            name: id.to_string(),
            provider: None,
            ip: "203.0.113.1".to_string(),
            status: ServerStatus::Ready,
            provider_server_id: None,
            integration_id: None,
            provisioning_integration_id: None,
            provider_ssh_key_id: None,
            username: Some("root".to_string()),
            port: Some(22),
            password: None,
            sudo_password: None,
            initial_private_key: None,
            initial_agent_public_key: None,
            managed_username: provisioned.then(|| "deploy".to_string()),
            managed_private_key: Some("PRIV".to_string()),
            managed_public_key: Some("PUB".to_string()),
            admin_private_key: Some("ADMIN".to_string()),
            admin_public_key: Some("ADMINPUB".to_string()),
            tunnel: Some(ServerTunnel {
                integration_id: "int-cf".to_string(),
                zone_id: "z".to_string(),
                zone_name: "example.com".to_string(),
                ssh_subdomain: "ssh".to_string(),
                tunnel_id: materialized.then(|| "old-id".to_string()),
                tunnel_token: materialized.then(|| "old-tok".to_string()),
                dns_record_id: materialized.then(|| "rec".to_string()),
                previous_tunnel_id: None,
                previous_tunnel_token: None,
            }),
            dns_providers: vec![],
            rotated_generation,
            rotation_in_progress: false,
            rotation_error: None,
            previous_initial_public: None,
            previous_managed_public: None,
            previous_admin_public: None,
            rotation: None,
            created_at: "2025-01-01T00:00:00Z".to_string(),
        }
    }

    /// Adds a member to `team_id` and returns its secret key.
    async fn add_member(team: &TeamService, team_id: &str) -> String {
        let member = crypto::test_helpers::generate_secret_key();
        let member_signing = TeamService::signing_keypair_from_secret(&member).unwrap();
        team.add_member(
            team_id,
            &derive_public_key(&member).unwrap(),
            &crypto::verifying_key_to_base64(&member_signing.verifying_key()),
            "Member",
            crate::domain::teams::model::TeamRole::Member,
        )
        .await
        .expect("add a member");
        member
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn only_an_admin_gets_a_server_to_act_on_its_host() {
        let (_dir, pool, team_id, secret) = setup().await;
        let team = TeamService::with_key(pool.clone(), secret.clone());
        team.mutate_as_admin(&team_id, |p, _| {
            p.servers.push(tunneled_server("srv-1", true, 0, false));
            Ok(())
        })
        .await
        .expect("inject server");
        let member = add_member(&team, &team_id).await;

        let admin = ServerService::new(TeamService::with_key(pool.clone(), secret));
        let server = admin
            .get_server_for_admin(&team_id, "srv-1", "Re-provision a server")
            .await
            .expect("an admin gets the server");
        assert!(server.admin_private_key.is_some());

        let member = ServerService::new(TeamService::with_key(pool, member));
        let refused = member
            .get_server_for_admin(&team_id, "srv-1", "Re-provision a server")
            .await;
        assert!(
            matches!(
                refused,
                Err(ServerError::Team(
                    crate::domain::teams::error::TeamError::NotAdmin(_)
                ))
            ),
            "a member is refused before any host action: {refused:?}"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn each_dns01_zone_joins_the_server_once_and_the_gesture_replays() {
        use crate::domain::dns01::provider::{Dns01Credential, Dns01Provider};
        let (_dir, pool, team_id, secret) = setup().await;
        let team = TeamService::with_key(pool.clone(), secret.clone());
        let service = ServerService::new(TeamService::with_key(pool.clone(), secret.clone()));
        team.mutate_as_admin(&team_id, |p, _| {
            let mut server = tunneled_server("srv-1", true, 0, false);
            server.tunnel = None;
            p.servers.push(server);
            Ok(())
        })
        .await
        .expect("inject server");
        let zone = |zone: &str| Dns01Credential {
            provider: Dns01Provider::Cloudflare,
            zone: zone.into(),
        };

        for credential in [
            zone("example.com"),
            zone("example.com"),
            zone("example.org"),
        ] {
            service
                .register_dns01_credential(&team_id, "srv-1", credential)
                .await
                .expect("register the credential");
        }
        let server = service.get_server(&team_id, "srv-1").await.unwrap();
        assert_eq!(
            server.dns_providers,
            vec![zone("example.com"), zone("example.org")]
        );

        let missing = service
            .register_dns01_credential(&team_id, "srv-2", zone("example.com"))
            .await;
        assert!(matches!(missing, Err(ServerError::Team(crate::domain::teams::error::TeamError::InvalidInput(message))) if message == "Server srv-2 not found"));
    }

    /// The provider creates a billed server before the blob write that would
    /// refuse a member, so the refusal comes first. The integration is unknown,
    /// which keeps the test off the network whatever the order.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_member_is_refused_before_the_provider_creates_a_server() {
        let (_dir, pool, team_id, secret) = setup().await;
        let team = TeamService::with_key(pool.clone(), secret);
        let member = add_member(&team, &team_id).await;

        let refused = ServerService::new(TeamService::with_key(pool, member))
            .add_provider_server(
                &team_id,
                AddProviderServerParams {
                    name: "web".to_string(),
                    integration_id: "int-missing".to_string(),
                    region_slug: "fra1".to_string(),
                    size_slug: "s-1vcpu-1gb".to_string(),
                    tunnel: None,
                },
            )
            .await;
        assert!(
            matches!(
                refused,
                Err(ServerError::Team(
                    crate::domain::teams::error::TeamError::NotAdmin(_)
                ))
            ),
            "a member is refused before any provider call: {refused:?}"
        );
    }

    /// The crash-anchored cutover lifecycle: a removal exposes a tunneled
    /// provisioned server; `persist_rotated_tunnel` captures the old id/token into
    /// `previous_*` without advancing the generation (still exposed, still listed);
    /// `complete_rotation` settles the generation AND clears the crash anchor (no
    /// longer exposed, no longer listed).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn persist_then_complete_drives_the_tunnel_cutover() {
        let (_dir, pool, team_id, secret) = setup().await;
        let team = TeamService::with_key(pool.clone(), secret.clone());
        let service = ServerService::new(TeamService::with_key(pool.clone(), secret.clone()));

        // A tunneled provisioned server born at gen 0…
        team.mutate_as_admin(&team_id, |p, _| {
            p.servers.push(tunneled_server("srv-1", true, 0, true));
            Ok(())
        })
        .await
        .expect("inject server");
        // …a removal advances the generation, exposing it.
        team.mutate_as_admin(&team_id, |p, _| {
            p.rotation_generation += 1;
            Ok(())
        })
        .await
        .expect("bump generation");

        assert_eq!(
            service.servers_needing_rotation(&team_id).await.unwrap(),
            vec!["srv-1".to_string()],
            "the exposed provisioned tunneled server is listed for rotation"
        );

        // Persist the replacement tunnel, captures the old as the crash anchor and
        // does NOT advance the generation (the cutover isn't done).
        service
            .persist_rotated_tunnel(
                &team_id,
                "srv-1",
                "new-id".to_string(),
                "new-tok".to_string(),
            )
            .await
            .expect("persist rotated tunnel");
        let s = service.get_server(&team_id, "srv-1").await.unwrap();
        let t = s.tunnel.as_ref().unwrap();
        assert_eq!(t.tunnel_id.as_deref(), Some("new-id"));
        assert_eq!(t.tunnel_token.as_deref(), Some("new-tok"));
        assert_eq!(t.previous_tunnel_id.as_deref(), Some("old-id"));
        assert_eq!(t.previous_tunnel_token.as_deref(), Some("old-tok"));
        assert!(s.rotation_in_progress);
        assert!(s.is_exposed(1), "still exposed until the cutover settles");

        // Settle: advances the generation AND clears the crash anchor.
        let (needs_rerun, _) = service
            .complete_rotation(&team_id, "srv-1", 1)
            .await
            .unwrap();
        assert!(!needs_rerun);
        let s = service.get_server(&team_id, "srv-1").await.unwrap();
        assert!(!s.is_exposed(1), "settled to the current generation");
        let t = s.tunnel.as_ref().unwrap();
        assert_eq!(t.previous_tunnel_id, None, "crash anchor cleared on settle");
        assert_eq!(t.previous_tunnel_token, None);
        assert!(!s.rotation_in_progress);
        assert!(
            service
                .servers_needing_rotation(&team_id)
                .await
                .unwrap()
                .is_empty(),
            "a settled server no longer needs rotation"
        );
    }

    /// `complete_rotation` never regresses a server to a LOWER generation: a stale
    /// rotation finishing with an old `target_generation` after a concurrent removal
    /// already settled the server higher must not pull it back to exposed.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn complete_rotation_is_monotonic() {
        let (_dir, pool, team_id, secret) = setup().await;
        let team = TeamService::with_key(pool.clone(), secret.clone());
        let service = ServerService::new(TeamService::with_key(pool.clone(), secret.clone()));

        team.mutate_as_admin(&team_id, |p, _| {
            // Already settled at generation 2…
            p.servers.push(tunneled_server("srv", true, 2, true));
            p.rotation_generation = 3; // …team advanced to 3 (exposed).
            Ok(())
        })
        .await
        .expect("inject server");

        // A stale rotation completing to target 1 must keep the higher generation.
        let (needs_rerun, _) = service.complete_rotation(&team_id, "srv", 1).await.unwrap();
        assert!(
            needs_rerun,
            "the team is at gen 3 > target 1, so a re-run is needed"
        );
        let s = service.get_server(&team_id, "srv").await.unwrap();
        assert_eq!(
            s.rotated_generation, 2,
            "complete_rotation never regresses the generation"
        );
    }

    /// An unprovisioned **cloud** server (a bootstrap key + a provider key id),
    /// last rotated at `rotated_generation`. With an empty `ip` it is `WaitingForIp`
    /// (the provider hasn't assigned an address yet), otherwise `Created`.
    fn cloud_server(id: &str, rotated_generation: u64, ip: &str) -> Server {
        Server {
            id: id.to_string(),
            name: id.to_string(),
            provider: Some(IntegrationType::DigitalOcean),
            ip: ip.to_string(),
            status: if ip.is_empty() {
                ServerStatus::WaitingForIp
            } else {
                ServerStatus::Created
            },
            provider_server_id: Some("123".to_string()),
            integration_id: Some("int-do".to_string()),
            provisioning_integration_id: Some("int-do".to_string()),
            provider_ssh_key_id: Some("key-1".to_string()),
            username: Some("root".to_string()),
            port: Some(22),
            password: None,
            sudo_password: None,
            initial_private_key: Some(format!("BOOTSTRAP-{id}")),
            initial_agent_public_key: None,
            managed_username: None,
            managed_private_key: Some("PRIV".to_string()),
            managed_public_key: Some("PUB".to_string()),
            admin_private_key: Some("ADMIN".to_string()),
            admin_public_key: Some("ADMINPUB".to_string()),
            tunnel: None,
            dns_providers: vec![],
            rotated_generation,
            rotation_in_progress: false,
            rotation_error: None,
            previous_initial_public: None,
            previous_managed_public: None,
            previous_admin_public: None,
            rotation: None,
            created_at: "2025-01-01T00:00:00Z".to_string(),
        }
    }

    /// `servers_needing_rotation` lists an exposed unprovisioned **cloud** server
    /// (its root bootstrap key must be rotated against the host) only once it has
    /// an IP to reach; a still-WaitingForIp one is skipped, and a manual server
    /// (no bootstrap key) is never listed (it settles in-blob). [Phase D]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn servers_needing_rotation_includes_exposed_bootstrap_with_ip_only() {
        let (_dir, pool, team_id, secret) = setup().await;
        let team = TeamService::with_key(pool.clone(), secret.clone());
        let service = ServerService::new(TeamService::with_key(pool.clone(), secret.clone()));

        team.mutate_as_admin(&team_id, |p, _| {
            // Cloud, unprovisioned, has IP + bootstrap → listed (rotate over SSH).
            p.servers.push(cloud_server("cloud", 0, "203.0.113.5"));
            // Cloud, unprovisioned, no IP yet → skipped (nothing to connect to).
            p.servers.push(cloud_server("noip", 0, ""));
            // Manual, unprovisioned (no bootstrap key) → never listed (in-blob).
            let mut manual = cloud_server("manual", 0, "203.0.113.6");
            manual.provider = None;
            manual.integration_id = None;
            manual.provider_ssh_key_id = None;
            manual.initial_private_key = None;
            p.servers.push(manual);
            p.rotation_generation = 1;
            Ok(())
        })
        .await
        .expect("inject servers");

        assert_eq!(
            service.servers_needing_rotation(&team_id).await.unwrap(),
            vec!["cloud".to_string()],
            "only the reachable cloud server with an exposed bootstrap is listed"
        );
    }

    /// `persist_rotated_bootstrap` records the new bootstrap private key AND anchors
    /// the old public key to purge, without advancing the generation: the server
    /// stays exposed (and listed) until the purge + settle run. The settle then both
    /// catches the server up AND clears the purge anchor, so a retry never orphans
    /// the removed member's original root key, and a settled server carries no
    /// anchor. [Phase D, purge anchor]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn persist_rotated_bootstrap_anchors_old_key_then_settle_clears_it() {
        let (_dir, pool, team_id, secret) = setup().await;
        let team = TeamService::with_key(pool.clone(), secret.clone());
        let service = ServerService::new(TeamService::with_key(pool.clone(), secret.clone()));

        team.mutate_as_admin(&team_id, |p, _| {
            p.servers.push(cloud_server("cloud", 0, "203.0.113.5"));
            p.rotation_generation = 1;
            Ok(())
        })
        .await
        .expect("inject server");

        service
            .persist_rotated_bootstrap(
                &team_id,
                "cloud",
                "ssh-ed25519 OLDPUB".to_string(),
                "BOOTSTRAP-NEW".to_string(),
            )
            .await
            .expect("persist rotated bootstrap");

        let s = service.get_server(&team_id, "cloud").await.unwrap();
        assert_eq!(
            s.initial_private_key.as_deref(),
            Some("BOOTSTRAP-NEW"),
            "the new bootstrap key is persisted (the crash anchor)"
        );
        assert_eq!(
            s.previous_initial_public.as_deref(),
            Some("ssh-ed25519 OLDPUB"),
            "the old public key is anchored for a retry-safe purge"
        );
        assert!(s.rotation_in_progress);
        assert!(
            s.is_exposed(1),
            "persisting the new key does not settle the generation"
        );
        assert_eq!(
            service.servers_needing_rotation(&team_id).await.unwrap(),
            vec!["cloud".to_string()],
            "still listed for rotation until the purge + settle complete"
        );

        // Settle: catches the server up AND clears the purge anchor.
        let (needs_rerun, _) = service
            .complete_rotation(&team_id, "cloud", 1)
            .await
            .unwrap();
        assert!(!needs_rerun);
        let s = service.get_server(&team_id, "cloud").await.unwrap();
        assert!(!s.is_exposed(1), "settled to the current generation");
        assert_eq!(
            s.previous_initial_public, None,
            "the purge anchor is cleared on settle"
        );
    }

    /// `persist_rotated_keys` anchors the old managed/admin public keys (the keys it
    /// must still purge) without advancing the generation; the settle then clears
    /// the anchors. So an interrupted SSH purge never orphans a removed member's
    /// keys on a retry, and a settled server carries no anchor. [Phase B purge
    /// anchor, the identical defect the Phase D review surfaced]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn persist_rotated_keys_anchors_old_keys_then_settle_clears_them() {
        let (_dir, pool, team_id, secret) = setup().await;
        let team = TeamService::with_key(pool.clone(), secret.clone());
        let service = ServerService::new(TeamService::with_key(pool.clone(), secret.clone()));

        team.mutate_as_admin(&team_id, |p, _| {
            let mut s = tunneled_server("prov", true, 0, false);
            s.tunnel = None;
            s.managed_public_key = Some("ssh-ed25519 OLD_M".to_string());
            s.admin_public_key = Some("ssh-ed25519 OLD_A".to_string());
            p.servers.push(s);
            p.rotation_generation = 1;
            Ok(())
        })
        .await
        .expect("inject server");

        let keys = RotatedKeys {
            managed_private_key: "NEW_M_PRIV".to_string(),
            managed_public_key: "ssh-ed25519 NEW_M".to_string(),
            admin_private_key: "NEW_A_PRIV".to_string(),
            admin_public_key: "ssh-ed25519 NEW_A".to_string(),
        };
        service
            .persist_rotated_keys(
                &team_id,
                "prov",
                "ssh-ed25519 OLD_M".to_string(),
                "ssh-ed25519 OLD_A".to_string(),
                keys,
            )
            .await
            .expect("persist rotated keys");

        let s = service.get_server(&team_id, "prov").await.unwrap();
        assert_eq!(s.managed_public_key.as_deref(), Some("ssh-ed25519 NEW_M"));
        assert_eq!(
            s.previous_managed_public.as_deref(),
            Some("ssh-ed25519 OLD_M"),
            "the old managed key is anchored for a retry-safe purge"
        );
        assert_eq!(
            s.previous_admin_public.as_deref(),
            Some("ssh-ed25519 OLD_A"),
            "the old admin key is anchored for a retry-safe purge"
        );
        assert!(s.is_exposed(1), "persisting new keys does not settle");

        service
            .complete_rotation(&team_id, "prov", 1)
            .await
            .unwrap();
        let s = service.get_server(&team_id, "prov").await.unwrap();
        assert!(!s.is_exposed(1), "settled to the current generation");
        assert_eq!(
            s.previous_managed_public, None,
            "the managed purge anchor is cleared on settle"
        );
        assert_eq!(
            s.previous_admin_public, None,
            "the admin purge anchor is cleared on settle"
        );
    }

    /// `servers_needing_rotation` lists an exposed **unprovisioned** server only
    /// when its tunnel is materialized (its live connector token must be torn
    /// down), never a tunnel-less one (handled in-blob) nor one mid-provisioning.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn servers_needing_rotation_includes_only_materialized_unprovisioned() {
        let (_dir, pool, team_id, secret) = setup().await;
        let team = TeamService::with_key(pool.clone(), secret.clone());
        let service = ServerService::new(TeamService::with_key(pool.clone(), secret.clone()));

        team.mutate_as_admin(&team_id, |p, _| {
            // Unprovisioned + materialized tunnel → listed (token to tear down).
            p.servers.push(tunneled_server("mat", false, 0, true));
            // Unprovisioned + no materialized tunnel → never listed (in-blob).
            let mut bare = tunneled_server("bare", false, 0, false);
            bare.tunnel = None;
            p.servers.push(bare);
            // Mid-provisioning + materialized → skipped (don't race the run).
            let mut provisioning = tunneled_server("provisioning", false, 0, true);
            provisioning.status = ServerStatus::Provisioning;
            p.servers.push(provisioning);
            // Expose them all.
            p.rotation_generation = 1;
            Ok(())
        })
        .await
        .expect("inject servers");

        assert_eq!(
            service.servers_needing_rotation(&team_id).await.unwrap(),
            vec!["mat".to_string()],
            "only the unprovisioned materialized-tunnel server is listed"
        );
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn renaming_a_server_only_changes_its_trimmed_name() {
        let (_dir, pool, team_id, secret) = setup().await;
        let team = TeamService::with_key(pool, secret);
        team.mutate_as_admin(&team_id, |payload, _| {
            payload.servers.push(tunneled_server("first", true, 0, true));
            payload.servers.push(tunneled_server("second", true, 0, false));
            Ok(())
        })
        .await
        .unwrap();
        let service = ServerService::new(team);
        let first = service.get_server(&team_id, "first").await.unwrap();
        let mut second = service.get_server(&team_id, "second").await.unwrap();
        service.rename_server(&team_id, "second", "  staging  ".into()).await.unwrap();
        second.name = "staging".into();
        assert_eq!(service.get_server(&team_id, "first").await.unwrap(), first);
        assert_eq!(service.get_server(&team_id, "second").await.unwrap(), second);
    }
}
