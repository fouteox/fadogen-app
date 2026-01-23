//! Blob data models.

use serde::{Deserialize, Serialize};

/// User blob containing synced data.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserBlob {
    /// Schema version for future migrations.
    pub version: u8,
    /// URLs of team repositories.
    pub team_repos: Vec<String>,
    /// Unix timestamp of creation.
    pub created_at: i64,
    /// Unix timestamp of last update.
    pub updated_at: i64,
}

impl Default for UserBlob {
    fn default() -> Self {
        let now = chrono::Utc::now().timestamp();
        Self {
            version: 1,
            team_repos: Vec::new(),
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
