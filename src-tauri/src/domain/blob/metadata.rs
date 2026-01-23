//! Blob metadata models for sync tracking.

use serde::{Deserialize, Serialize};

/// Sync status for the user blob.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SyncStatus {
    /// Blob exists locally only, never synced.
    #[default]
    LocalOnly,
    /// Blob is synced with remote.
    Synced,
    /// Local changes exist that haven't been pushed.
    OutOfSync,
}

impl SyncStatus {
    /// Converts from database string representation.
    pub fn from_str(s: &str) -> Self {
        match s {
            "synced" => Self::Synced,
            "out_of_sync" => Self::OutOfSync,
            _ => Self::LocalOnly,
        }
    }

    /// Converts to database string representation.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::LocalOnly => "local_only",
            Self::Synced => "synced",
            Self::OutOfSync => "out_of_sync",
        }
    }
}

/// Metadata about blob synchronization state.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlobMetadata {
    /// Current sync status.
    pub sync_status: SyncStatus,
    /// Remote URL for syncing (if configured).
    pub sync_url: Option<String>,
    /// Unix timestamp of last successful sync.
    pub last_sync_at: Option<i64>,
    /// ETag from last sync for cache validation.
    pub etag: Option<String>,
}

impl Default for BlobMetadata {
    fn default() -> Self {
        Self {
            sync_status: SyncStatus::LocalOnly,
            sync_url: None,
            last_sync_at: None,
            etag: None,
        }
    }
}

/// Partial update for blob sync metadata after successful sync.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlobSyncUpdate {
    pub last_sync_at: Option<i64>,
    pub etag: Option<String>,
}
