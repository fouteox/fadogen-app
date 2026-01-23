//! Blob data models.

use serde::{Deserialize, Serialize};

use crate::domain::teams::model::{Integration, Server, TeamMember};

/// Backup of a local team for inclusion in the user blob.
/// Contains all data needed to restore the team on another device.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalTeamBackup {
    /// Team ID (UUID).
    pub id: String,
    /// Display name of the team.
    pub name: String,
    /// Optional description.
    pub description: Option<String>,
    /// Cloud provider integrations.
    pub integrations: Vec<Integration>,
    /// Deployed servers.
    pub servers: Vec<Server>,
    /// Team members.
    pub members: Vec<TeamMember>,
    /// When the team was created (RFC3339).
    pub created_at: String,
    /// When the team was last updated (RFC3339).
    pub updated_at: String,
}

/// User blob containing synced data and local teams backup.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserBlob {
    /// Schema version for future migrations.
    pub version: u8,
    /// URLs of team repositories (synced teams via GitHub).
    pub team_repos: Vec<String>,
    /// Local teams backup (teams without sync_url).
    #[serde(default)]
    pub local_teams: Vec<LocalTeamBackup>,
    /// Unix timestamp of creation.
    pub created_at: i64,
    /// Unix timestamp of last update.
    pub updated_at: i64,
}

impl Default for UserBlob {
    fn default() -> Self {
        let now = chrono::Utc::now().timestamp();
        Self {
            version: 2,
            team_repos: Vec::new(),
            local_teams: Vec::new(),
            created_at: now,
            updated_at: now,
        }
    }
}

impl UserBlob {
    /// Creates a new empty blob with current timestamps.
    pub fn new() -> Self {
        Self::default()
    }

    /// Updates the `updated_at` timestamp to now.
    pub fn touch(&mut self) {
        self.updated_at = chrono::Utc::now().timestamp();
    }
}

/// Structure for the exported user.spin file (readable JSON format).
/// Similar to OpaqueTeamFile for team.spin.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserBlobFile {
    /// Schema version.
    pub version: u8,
    /// Encrypted blob data encoded in Base64.
    pub data: String,
}
