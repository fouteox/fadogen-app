//! Wire format for P2P sync messages.

use serde::{Deserialize, Serialize};

/// Largest gossip frame the transport accepts, framing included.
pub const MAX_SYNC_MESSAGE_BYTES: usize = 65_536;

/// Largest serialized gossip message that still fits one frame. The margin covers
/// what iroh-gossip wraps around a payload: message ids, enum tags and length
/// prefixes.
pub const MAX_SYNC_PAYLOAD_BYTES: usize = MAX_SYNC_MESSAGE_BYTES - 1_024;

/// Largest team blob a device fetches from a peer or accepts in an invitation.
pub const MAX_TEAM_BLOB_BYTES: usize = 16 * 1024 * 1024;

/// Largest team blob a write that adds records to the team may persist when peers
/// fetch blobs up to `max_team_blob_bytes`. The other half is headroom for the writes
/// that are never refused, member removals, incident declarations and credential
/// rotations, and for the listener's merges, so that they still reach every peer.
pub const fn growth_budget(max_team_blob_bytes: usize) -> usize {
    max_team_blob_bytes / 2
}

/// [`growth_budget`] under [`MAX_TEAM_BLOB_BYTES`].
pub const TEAM_BLOB_GROWTH_BUDGET_BYTES: usize = growth_budget(MAX_TEAM_BLOB_BYTES);

/// Whether peers fetch a team blob of `len` bytes. A larger blob stays on the device
/// holding it, so the change that produced it must say so.
pub const fn peers_fetch(len: usize) -> bool {
    len <= MAX_TEAM_BLOB_BYTES
}

/// Gossip announcement of a team blob. The blob itself travels point to point over
/// [`super::blob_transfer::TEAM_BLOB_ALPN`], so this message stays a few hundred bytes
/// whatever the team holds.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncMessage {
    /// Monotonic version for fast anti-replay (before decryption).
    pub version: u64,
    /// SHA-256 hex digest of the complete TeamBlobFile JSON, which the receiver fetches
    /// and verifies against it.
    pub blob_hash: String,
    /// Endpoint that published the blob and serves it.
    pub provider: String,
    /// Makes every announcement unique. Gossip drops a byte-identical message for 90
    /// seconds after first receipt, which would swallow a re-announcement meant for a
    /// peer whose fetch failed.
    pub nonce: u64,
}

impl SyncMessage {
    /// Announces the blob whose SHA-256 hex digest is `blob_hash`, served by `provider`.
    pub fn announce(version: u64, blob_hash: String, provider: iroh::EndpointId) -> Self {
        Self {
            version,
            blob_hash,
            provider: provider.to_string(),
            nonce: fastrand::u64(..),
        }
    }
}
