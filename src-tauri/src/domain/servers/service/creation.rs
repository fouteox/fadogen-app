use super::*;
use crate::domain::servers::model::TunnelConfigParams;
use crate::domain::teams::model::{DEFAULT_SSH_PORT, ServerTunnel};
use crate::infra::ssh::generate_ed25519_keypair;

mod cloud;

impl ServerService {
    /// Adds a custom SSH server (no cloud provider), whose sshd listens on
    /// `sshd_port`.
    pub async fn add_custom_server(
        &self,
        team_id: &str,
        params: AddCustomServerParams,
        sshd_port: u16,
    ) -> Result<(Server, BlobUpdate)> {
        let mut server = new_server(params.name)?;
        server.tunnel = params.tunnel.map(Into::into);
        server.ip = params.ip;
        server.username = params.username.or(server.username);
        server.port = params.port.or(server.port);
        server.sshd_port = sshd_port;
        server.password = params.password;
        server.sudo_password = params.sudo_password;
        server.initial_agent_public_key = params.agent_public_key;
        self.team_service
            .mutate_as_admin_within_growth_budget(team_id, move |payload, _| {
                Ok(record(payload, server))
            })
            .await
            .map_err(ServerError::from)
    }

    /// Authorize a separate bootstrap key for the initial root connection.
    /// Managed and admin keys are deployed later during provisioning.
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

        let bootstrap = generate_ed25519_keypair()?;
        // Generate every key before asking the provider for a billed server.
        let mut server = new_server(params.name.clone())?;
        let (info, registered_id) =
            cloud::create(&provider, &token, &params, &bootstrap.public_openssh).await?;
        server.ip = info.public_ipv4.unwrap_or_default();
        server.status = if server.ip.is_empty() {
            ServerStatus::WaitingForIp
        } else {
            ServerStatus::Created
        };
        server.provider = Some(int_type);
        server.provider_server_id = Some(info.provider_id);
        server.integration_id = Some(params.integration_id.clone());
        server.provisioning_integration_id = Some(params.integration_id);
        server.provider_ssh_key_id = registered_id;
        server.initial_private_key = Some(bootstrap.private_openssh);
        server.tunnel = params.tunnel.map(Into::into);
        self.team_service
            .mutate_as_admin(team_id, move |payload, _| Ok(record(payload, server)))
            .await
            .map_err(ServerError::from)
    }
}

/// The team generation is read inside the mutation, after any provider wait.
/// Only the sanitized view leaves the team boundary.
fn record(payload: &mut TeamPayload, mut server: Server) -> Server {
    server.rotated_generation = payload.rotation_generation;
    server.created_at = crate::infra::now_rfc3339();
    payload.servers.push(server.clone());
    server.strip_sensitive()
}

impl From<TunnelConfigParams> for ServerTunnel {
    fn from(t: TunnelConfigParams) -> Self {
        Self {
            integration_id: t.integration_id,
            zone_id: t.zone_id,
            zone_name: t.zone_name,
            ssh_subdomain: t.ssh_subdomain,
            tunnel_id: None,
            tunnel_token: None,
            dns_record_id: None,
            previous_tunnel_id: None,
            previous_tunnel_token: None,
        }
    }
}

fn new_server(name: String) -> Result<Server> {
    let managed = generate_ed25519_keypair()?;
    let admin = generate_ed25519_keypair()?;
    Ok(Server {
        id: uuid::Uuid::new_v4().to_string(),
        name,
        provider: None,
        ip: String::new(),
        status: ServerStatus::Ready,
        provider_server_id: None,
        integration_id: None,
        provisioning_integration_id: None,
        provider_ssh_key_id: None,
        username: Some("root".into()),
        port: Some(DEFAULT_SSH_PORT),
        sshd_port: DEFAULT_SSH_PORT,
        password: None,
        sudo_password: None,
        initial_private_key: None,
        initial_agent_public_key: None,
        host_access: HostAccess::Initial,
        managed_username: None,
        managed_private_key: Some(managed.private_openssh),
        managed_public_key: Some(managed.public_openssh),
        admin_private_key: Some(admin.private_openssh),
        admin_public_key: Some(admin.public_openssh),
        tunnel: None,
        dns_providers: Vec::new(),
        rotated_generation: 0,
        rotation_in_progress: false,
        rotation_error: None,
        previous_initial_public: None,
        previous_managed_public: None,
        previous_admin_public: None,
        rotation: None,
        created_at: String::new(),
    })
}
