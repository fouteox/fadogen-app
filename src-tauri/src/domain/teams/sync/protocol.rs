//! Wire format for P2P sync messages.

use serde::{Deserialize, Serialize};

/// Largest gossip frame the transport accepts, framing included.
pub const MAX_SYNC_MESSAGE_BYTES: usize = 65_536;

/// Largest serialized [`SyncMessage`] that still fits one gossip frame. The margin
/// covers what iroh-gossip wraps around a payload: topic and message ids, enum tags
/// and length prefixes.
pub const MAX_SYNC_PAYLOAD_BYTES: usize = MAX_SYNC_MESSAGE_BYTES - 1_024;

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

    /// Whether this message fits one gossip frame. A blob that does not can be
    /// stored locally but never reaches a peer.
    pub fn fits_one_frame(&self) -> bool {
        serde_json::to_vec(self).is_ok_and(|wire| wire.len() <= MAX_SYNC_PAYLOAD_BYTES)
    }
}
