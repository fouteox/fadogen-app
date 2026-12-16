use super::*;

impl ServerService {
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
}
