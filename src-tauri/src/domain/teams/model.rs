//! Team domain models.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use super::envelope::TeamPayload;
use super::error::TeamError;
use crate::domain::integrations::model::IntegrationType;

/// Role of a user within a team.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum TeamRole {
    /// Full access including member management.
    Admin,
    /// Can use resources (deploy, view logs) but cannot manage members.
    Member,
}

impl FromStr for TeamRole {
    type Err = TeamError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "admin" => Ok(Self::Admin),
            "member" => Ok(Self::Member),
            _ => Err(TeamError::InvalidInput(format!("Invalid role: {}", s))),
        }
    }
}

impl fmt::Display for TeamRole {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Admin => write!(f, "admin"),
            Self::Member => write!(f, "member"),
        }
    }
}

/// A team that groups integrations, servers and members.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct Team {
    /// Unique identifier (UUID).
    pub id: String,
    /// Display name of the team.
    pub name: String,
    /// Optional description.
    pub description: Option<String>,
    /// Gossip topic ID for P2P sync (hex).
    pub topic_id: Option<String>,
    /// Cloud provider integrations.
    pub integrations: Vec<Integration>,
    /// Deployed servers.
    pub servers: Vec<Server>,
    /// Team members.
    pub members: Vec<TeamMember>,
    /// Number of members in the team.
    pub member_count: u32,
    /// Current user's role in this team.
    pub role: TeamRole,
    /// When the team was created.
    pub created_at: String,
    /// When the team was last updated.
    pub updated_at: String,
}

/// Database row for teams table.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct TeamRow {
    pub id: String,
    pub encrypted_blob: Option<String>,
    pub trusted_verifying_key: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl TeamRow {
    /// Convert to Team by combining DB row with decrypted blob payload.
    /// Teams cross the IPC boundary, so secrets are stripped from servers
    /// and integrations: the frontend never needs them.
    pub fn into_team(self, payload: TeamPayload, role: TeamRole) -> Team {
        let member_count = payload.members.len() as u32;
        Team {
            id: self.id,
            name: payload.name,
            description: payload.description,
            topic_id: payload.topic_id,
            integrations: payload
                .integrations
                .into_iter()
                .map(Integration::strip_sensitive)
                .collect(),
            servers: payload
                .servers
                .into_iter()
                .map(Server::strip_sensitive)
                .collect(),
            members: payload.members,
            member_count,
            role,
            created_at: self.created_at,
            updated_at: self.updated_at,
        }
    }
}

/// A member of a team (stored in encrypted blob payload).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TeamMember {
    /// Age public key of the member.
    pub public_key: String,
    /// Display name to identify the member.
    pub name: String,
    /// Role in the team.
    pub role: TeamRole,
    /// When the member was added (RFC3339).
    pub added_at: String,
}

/// A cloud provider integration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct Integration {
    /// Unique identifier (UUID).
    pub id: String,
    /// Cloud provider type.
    pub provider: IntegrationType,
    /// JSON-serialized IntegrationCredentials (lives in encrypted blob only).
    pub credentials: String,
    /// When the integration was created (RFC3339).
    pub created_at: String,
}

impl Integration {
    /// Clears the credentials before returning to the frontend.
    pub fn strip_sensitive(mut self) -> Self {
        self.credentials = String::new();
        self
    }
}

/// Database row for integrations table (metadata cache, no credentials).
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct IntegrationRow {
    pub id: String,
    pub provider: IntegrationType,
    pub created_at: String,
}

impl From<&Integration> for IntegrationRow {
    fn from(i: &Integration) -> Self {
        Self {
            id: i.id.clone(),
            provider: i.provider,
            created_at: i.created_at.clone(),
        }
    }
}

/// Status of a deployed server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(rename_all = "snake_case")]
pub enum ServerStatus {
    Created,
    WaitingForIp,
    Provisioning,
    Ready,
    Failed,
}

/// Cloudflare Tunnel configuration attached to a server.
///
/// The first group of fields is the **desired** config, collected when the
/// server is added (which Cloudflare account/zone owns it, and the SSH
/// subdomain). The `tunnel_*` / `dns_record_id` fields are **materialized** via
/// the Cloudflare API at the start of provisioning (`None` until then). Once
/// materialized, `tunnel_token` is sensitive (BLOB ONLY; stripped before
/// reaching the frontend).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ServerTunnel {
    /// Cloudflare integration that owns the zone (and its account).
    pub integration_id: String,
    /// DNS zone id the SSH hostname lives in.
    pub zone_id: String,
    /// DNS zone name, e.g. `example.com`.
    pub zone_name: String,
    /// Subdomain for SSH access, e.g. `ssh` → `ssh.example.com`.
    pub ssh_subdomain: String,
    /// Cloudflare tunnel id (UUID), materialized at provisioning.
    pub tunnel_id: Option<String>,
    /// Tunnel connector token (BLOB ONLY), materialized at provisioning.
    pub tunnel_token: Option<String>,
    /// DNS CNAME record id, materialized at provisioning (for teardown).
    pub dns_record_id: Option<String>,
}

impl ServerTunnel {
    /// The SSH hostname clients connect to, e.g. `ssh.example.com`.
    pub fn ssh_hostname(&self) -> String {
        format!("{}.{}", self.ssh_subdomain, self.zone_name)
    }
}

/// A deployed server.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct Server {
    /// Unique identifier (UUID).
    pub id: String,
    /// Server name.
    pub name: String,
    /// Cloud provider. `None` for custom SSH servers.
    pub provider: Option<IntegrationType>,
    /// Server IP address.
    pub ip: String,
    /// Current status.
    pub status: ServerStatus,
    /// ID at the cloud provider (e.g. droplet ID).
    pub provider_server_id: Option<String>,
    /// ID of the integration used to provision this server (None for manual servers).
    pub integration_id: Option<String>,
    /// Provider-side SSH key id registered at creation, for teardown on delete
    /// (None for manual servers and for Linode, which inlines raw keys).
    pub provider_ssh_key_id: Option<String>,
    // --- Initial access (the FIRST connection only; bootstrap of provisioning) ---
    /// Username for the initial connection (root for cloud, user-chosen for manual).
    pub username: Option<String>,
    /// SSH port.
    pub port: Option<u16>,
    /// Password for the initial connection (BLOB ONLY; cleared once provisioned).
    pub password: Option<String>,
    /// Sudo password (BLOB ONLY).
    pub sudo_password: Option<String>,
    /// Private key for the initial connection — the app bootstrap key injected
    /// at the provider (cloud). BLOB ONLY; cleared once provisioned.
    pub initial_private_key: Option<String>,
    /// Public key (OpenSSH) of the local SSH-agent identity to use for the
    /// initial connection of a manual server. Selects which agent key signs;
    /// the private key stays in the agent. Cleared once provisioned.
    pub initial_agent_public_key: Option<String>,
    // --- Managed access (ALL connections after provisioning; app-owned) ---
    /// User the app manages post-provisioning (the created `deploy` user, or the
    /// existing non-root user). `Some` exactly when provisioning has completed.
    pub managed_username: Option<String>,
    /// Dedicated app-generated private key for connections after provisioning,
    /// unique per server (BLOB ONLY).
    pub managed_private_key: Option<String>,
    /// Public half of the managed key, deployed to the target during
    /// provisioning (BLOB ONLY).
    pub managed_public_key: Option<String>,
    // --- Admin access (privileged automation identity; app-owned) ---
    /// Dedicated app-generated private key for the `admin` user — the key-only,
    /// passwordless-sudo management identity created on every server during
    /// provisioning. Used for privileged operations (closing the SSH port after
    /// a tunnel lockdown, future re-provisioning). Generated at creation, never
    /// cleared. BLOB ONLY.
    pub admin_private_key: Option<String>,
    /// Public half of the admin key, deployed to the target during provisioning
    /// (BLOB ONLY).
    pub admin_public_key: Option<String>,
    /// Cloudflare Tunnel configuration, when zero-trust SSH access is requested.
    /// `None` for a server reached directly over SSH.
    pub tunnel: Option<ServerTunnel>,
    /// lego DNS provider codes configured on this server's Traefik for the ACME
    /// DNS-01 challenge (e.g. `cloudflare`, `digitalocean`). Accumulates as sites
    /// on different DNS hosts are served. Empty for tunneled servers (Cloudflare
    /// terminates TLS at its edge) and for freshly provisioned servers.
    #[serde(default)]
    pub traefik_dns_providers: Vec<String>,
    /// Architecture (aarch64/amd64).
    pub architecture: Option<String>,
    /// When the server was created (RFC3339).
    pub created_at: String,
}

impl Server {
    /// Strips sensitive and internal fields before returning to the frontend.
    /// The tunnel's non-sensitive config (zone, subdomain) is kept so the UI
    /// can show the SSH hostname; only its connector token is cleared.
    pub fn strip_sensitive(mut self) -> Self {
        self.password = None;
        self.sudo_password = None;
        self.initial_private_key = None;
        self.initial_agent_public_key = None;
        self.managed_private_key = None;
        self.managed_public_key = None;
        self.admin_private_key = None;
        self.admin_public_key = None;
        self.provider_ssh_key_id = None;
        if let Some(tunnel) = self.tunnel.as_mut() {
            tunnel.tunnel_token = None;
        }
        self
    }
}

/// Database row for servers table (no sensitive fields).
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ServerRow {
    pub id: String,
    pub name: String,
    pub provider: Option<IntegrationType>,
    pub ip: String,
    pub status: ServerStatus,
    pub provider_server_id: Option<String>,
    pub integration_id: Option<String>,
    pub created_at: String,
}

impl From<ServerRow> for Server {
    fn from(row: ServerRow) -> Self {
        Self {
            id: row.id,
            name: row.name,
            provider: row.provider,
            ip: row.ip,
            status: row.status,
            provider_server_id: row.provider_server_id,
            integration_id: row.integration_id,
            provider_ssh_key_id: None,
            username: None,
            port: None,
            password: None,
            sudo_password: None,
            initial_private_key: None,
            initial_agent_public_key: None,
            managed_username: None,
            managed_private_key: None,
            managed_public_key: None,
            admin_private_key: None,
            admin_public_key: None,
            tunnel: None,
            traefik_dns_providers: Vec::new(),
            architecture: None,
            created_at: row.created_at,
        }
    }
}

impl From<&Server> for ServerRow {
    fn from(s: &Server) -> Self {
        Self {
            id: s.id.clone(),
            name: s.name.clone(),
            provider: s.provider,
            ip: s.ip.clone(),
            status: s.status,
            provider_server_id: s.provider_server_id.clone(),
            integration_id: s.integration_id.clone(),
            created_at: s.created_at.clone(),
        }
    }
}
