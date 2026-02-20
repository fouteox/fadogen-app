//! Wire format for P2P sync messages.

use serde::{Deserialize, Serialize};

/// Message broadcast over gossip for team blob synchronization.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncMessage {
    /// Complete TeamBlobFile JSON content.
    pub blob: String,
    /// Monotonic version for fast anti-replay (before decryption).
    pub version: u64,
    /// SHA-256 hex digest of `blob` for tiebreaker on equal versions.
    pub blob_hash: String,
}

impl SyncMessage {
    pub fn new(blob: String, version: u64) -> Self {
        let blob_hash = crate::domain::teams::crypto::sha256_hex(blob.as_bytes());
        Self {
            blob,
            version,
            blob_hash,
        }
    }
}
