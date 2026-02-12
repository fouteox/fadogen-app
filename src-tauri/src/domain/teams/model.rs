//! Team domain models.

use serde::{Deserialize, Serialize};

/// Sync status for teams with a sync URL.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SyncStatus {
    Pending,
    Synced,
    Error,
}

impl SyncStatus {
    pub fn from_str(s: &str) -> Option<Self> {
        match s {
            "pending" => Some(Self::Pending),
            "synced" => Some(Self::Synced),
            "error" => Some(Self::Error),
            _ => None,
        }
    }
}

/// Role of a user within a team.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TeamRole {
    /// Full access including member management.
    Admin,
    /// Can use resources (deploy, view logs) but cannot manage members.
    Member,
}

/// A team that groups integrations, servers and members.
/// Can be local (no sync_url) or synchronized via GitHub (with sync_url).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Team {
    /// Unique identifier (UUID for local, SHA256 hash for synced).
    pub id: String,
    /// Display name of the team.
    pub name: String,
    /// Optional description.
    pub description: Option<String>,
    /// GitHub repository URL for synced teams (None = local team).
    pub sync_url: Option<String>,
    /// Sync status (only set if sync_url is Some).
    pub sync_status: Option<SyncStatus>,
    /// Last sync timestamp in Unix epoch (only for synced teams).
    pub last_sync_at: Option<i64>,
    /// Cloud provider integrations.
    pub integrations: Vec<Integration>,
    /// Deployed servers.
    pub servers: Vec<Server>,
    /// Team members (only populated for admins or when explicitly requested).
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
    pub name: String,
    pub description: Option<String>,
    pub sync_url: Option<String>,
    pub sync_status: Option<String>,
    pub last_sync_at: Option<i64>,
    pub created_at: String,
    pub updated_at: String,
}

impl TeamRow {
    /// Convert to Team with additional data.
    pub fn into_team(
        self,
        integrations: Vec<Integration>,
        servers: Vec<Server>,
        members: Vec<TeamMember>,
        role: TeamRole,
    ) -> Team {
        let member_count = members.len() as u32;
        Team {
            id: self.id,
            name: self.name,
            description: self.description,
            sync_url: self.sync_url,
            sync_status: self.sync_status.and_then(|s| SyncStatus::from_str(&s)),
            last_sync_at: self.last_sync_at,
            integrations,
            servers,
            members,
            member_count,
            role,
            created_at: self.created_at,
            updated_at: self.updated_at,
        }
    }
}

/// A member of a team (stored in encrypted blob payload for synced teams).
#[derive(Debug, Clone, Serialize, Deserialize)]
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
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Integration {
    /// Unique identifier (UUID).
    pub id: String,
    /// Provider name (e.g., "digitalocean", "hetzner", "cloudflare").
    pub provider: String,
    /// User-given name for this integration.
    pub name: String,
    /// API token.
    pub token: String,
    /// When the integration was created (RFC3339).
    pub created_at: String,
}

/// Database row for integrations table.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct IntegrationRow {
    pub id: String,
    pub provider: String,
    pub name: String,
    pub token: String,
    pub created_at: String,
}

impl From<IntegrationRow> for Integration {
    fn from(row: IntegrationRow) -> Self {
        Self {
            id: row.id,
            provider: row.provider,
            name: row.name,
            token: row.token,
            created_at: row.created_at,
        }
    }
}

impl From<&Integration> for IntegrationRow {
    fn from(i: &Integration) -> Self {
        Self {
            id: i.id.clone(),
            provider: i.provider.clone(),
            name: i.name.clone(),
            token: i.token.clone(),
            created_at: i.created_at.clone(),
        }
    }
}

/// A deployed server.
#[derive(Debug, Clone, Serialize, Deserialize)]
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
    /// ID of the integration used to provision this server.
    pub integration_id: String,
    /// When the server was created (RFC3339).
    pub created_at: String,
}

/// Database row for servers table.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ServerRow {
    pub id: String,
    pub name: String,
    pub provider: String,
    pub ip: String,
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
            integration_id: row.integration_id.unwrap_or_default(),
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
            integration_id: if s.integration_id.is_empty() {
                None
            } else {
                Some(s.integration_id.clone())
            },
            created_at: s.created_at.clone(),
        }
    }
}
