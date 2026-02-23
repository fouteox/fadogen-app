//! Team domain models.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use super::envelope::TeamPayload;
use super::error::TeamError;

/// Role of a user within a team.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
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
#[derive(Debug, Clone, Serialize, Deserialize)]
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
    pub fn into_team(self, payload: TeamPayload, role: TeamRole) -> Team {
        let member_count = payload.members.len() as u32;
        Team {
            id: self.id,
            name: payload.name,
            description: payload.description,
            topic_id: payload.topic_id,
            integrations: payload.integrations,
            servers: payload.servers,
            members: payload.members,
            member_count,
            role,
            created_at: self.created_at,
            updated_at: self.updated_at,
        }
    }
}

/// A member of a team (stored in encrypted blob payload).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Integration {
    /// Unique identifier (UUID).
    pub id: String,
    /// Provider name (e.g., "digitalocean", "hetzner", "cloudflare").
    pub provider: String,
    /// JSON-serialized IntegrationCredentials (lives in encrypted blob only).
    pub credentials: String,
    /// When the integration was created (RFC3339).
    pub created_at: String,
}

/// Database row for integrations table (metadata cache, no credentials).
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct IntegrationRow {
    pub id: String,
    pub provider: String,
    pub created_at: String,
}

impl From<&Integration> for IntegrationRow {
    fn from(i: &Integration) -> Self {
        Self {
            id: i.id.clone(),
            provider: i.provider.clone(),
            created_at: i.created_at.clone(),
        }
    }
}

/// Status of a deployed server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServerStatus {
    Created,
    WaitingForIp,
    Provisioning,
    Ready,
    Failed,
}

impl fmt::Display for ServerStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Created => write!(f, "created"),
            Self::WaitingForIp => write!(f, "waiting_for_ip"),
            Self::Provisioning => write!(f, "provisioning"),
            Self::Ready => write!(f, "ready"),
            Self::Failed => write!(f, "failed"),
        }
    }
}

impl FromStr for ServerStatus {
    type Err = TeamError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "created" => Ok(Self::Created),
            "waiting_for_ip" => Ok(Self::WaitingForIp),
            "provisioning" => Ok(Self::Provisioning),
            "ready" => Ok(Self::Ready),
            "failed" => Ok(Self::Failed),
            _ => Err(TeamError::InvalidInput(format!(
                "Invalid server status: {s}"
            ))),
        }
    }
}

/// A deployed server.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Server {
    /// Unique identifier (UUID).
    pub id: String,
    /// Server name.
    pub name: String,
    /// Provider name.
    pub provider: String,
    /// Server IP address.
    pub ip: String,
    /// Current status.
    pub status: ServerStatus,
    /// ID at the cloud provider (e.g. droplet ID).
    pub provider_server_id: Option<String>,
    /// ID of the integration used to provision this server (None for manual servers).
    pub integration_id: Option<String>,
    /// SSH username.
    pub username: Option<String>,
    /// SSH port.
    pub port: Option<u16>,
    /// SSH password (BLOB ONLY — never in SQLite cache).
    pub password: Option<String>,
    /// Sudo password (BLOB ONLY).
    pub sudo_password: Option<String>,
    /// SSH private key (BLOB ONLY).
    pub ssh_private_key: Option<String>,
    /// SSH public key (BLOB ONLY).
    pub ssh_public_key: Option<String>,
    /// Architecture (aarch64/amd64).
    pub architecture: Option<String>,
    /// When the server was created (RFC3339).
    pub created_at: String,
}

impl Server {
    pub const CUSTOM_PROVIDER: &str = "custom";
}

/// Database row for servers table (no sensitive fields).
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ServerRow {
    pub id: String,
    pub name: String,
    pub provider: String,
    pub ip: String,
    pub status: String,
    pub provider_server_id: Option<String>,
    pub integration_id: Option<String>,
    pub created_at: String,
}

impl From<ServerRow> for Server {
    fn from(row: ServerRow) -> Self {
        let status = row.status.parse().unwrap_or(ServerStatus::Created);
        Self {
            id: row.id,
            name: row.name,
            provider: row.provider,
            ip: row.ip,
            status,
            provider_server_id: row.provider_server_id,
            integration_id: row.integration_id,
            username: None,
            port: None,
            password: None,
            sudo_password: None,
            ssh_private_key: None,
            ssh_public_key: None,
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
            provider: s.provider.clone(),
            ip: s.ip.clone(),
            status: s.status.to_string(),
            provider_server_id: s.provider_server_id.clone(),
            integration_id: s.integration_id.clone(),
            created_at: s.created_at.clone(),
        }
    }
}
