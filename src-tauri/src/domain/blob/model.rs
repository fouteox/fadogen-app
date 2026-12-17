//! Blob data models.

use serde::{Deserialize, Serialize};

/// Backup of a local team for inclusion in the user blob.
/// Preserves the raw encrypted blob (no re-encryption) so P2P sync
/// continues to work after import on a new device.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LocalTeamBackup {
    /// Team ID (UUID).
    pub id: String,
    /// Raw encrypted blob from the DB (AGE-encrypted team data).
    pub encrypted_blob: String,
    /// Control-plane TOFU anchor: the pinned genesis-op hash (always present).
    pub trusted_genesis_hash: String,
    /// Known peers for P2P bootstrap.
    pub peers: Vec<PeerBackup>,
    /// When the team was created (RFC3339).
    pub created_at: String,
    /// When the team was last updated (RFC3339).
    pub updated_at: String,
}

/// Peer node info for P2P bootstrap (serialized in the user blob).
/// Only stores NodeIds, relay URLs are resolved at runtime via DNS discovery.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PeerBackup {
    pub node_id: String,
}

/// User blob containing local teams backup.
#[derive(Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct UserBlob {
    /// Local teams backup.
    pub local_teams: Vec<LocalTeamBackup>,
    /// ID of the team that was selected when the blob was exported.
    pub current_team_id: Option<String>,
    /// Known device NodeIds for cross-device P2P sync.
    pub device_node_ids: Vec<String>,
    /// Personal blob version at export time, so the importing device starts
    /// from the right version and avoids same-version collisions.
    pub personal_blob_version: u64,
    /// GitHub token synced across devices.
    pub github_token: Option<String>,
    /// Unix timestamp of creation.
    pub created_at: i64,
    /// Unix timestamp of last update.
    pub updated_at: i64,
}

impl std::fmt::Debug for UserBlob {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("UserBlob")
            .field("personal_blob_version", &self.personal_blob_version)
            .field("team_count", &self.local_teams.len())
            .finish_non_exhaustive()
    }
}

impl Default for UserBlob {
    fn default() -> Self {
        let now = chrono::Utc::now().timestamp();
        Self {
            local_teams: Vec::new(),
            current_team_id: None,
            device_node_ids: Vec::new(),
            personal_blob_version: 0,
            github_token: None,
            created_at: now,
            updated_at: now,
        }
    }
}

impl UserBlob {
    /// Only encrypted backups and native sync need the token.
    pub(crate) fn for_webview(mut self) -> Self {
        self.github_token = None;
        self
    }

    /// Creates a new empty blob with current timestamps.
    pub fn new() -> Self {
        Self::default()
    }

    /// Updates the `updated_at` timestamp to now.
    pub fn touch(&mut self) {
        self.updated_at = chrono::Utc::now().timestamp();
    }
}

/// Structure for the exported user.fadogen file (readable JSON format).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserBlobFile {
    /// Encrypted blob data encoded in Base64.
    pub data: String,
}
