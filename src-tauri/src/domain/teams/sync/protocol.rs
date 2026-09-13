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

/// Refuses a gossip message too large for one frame before it is queued: iroh-gossip
/// would accept it, then stop sending to that neighbor on every topic (ADR 0024).
pub fn ensure_fits_one_frame(wire: &[u8]) -> crate::domain::teams::error::Result<()> {
    if wire.len() > MAX_SYNC_PAYLOAD_BYTES {
        return Err(crate::domain::teams::error::TeamError::Sync(format!(
            "A {}-byte sync message does not fit one gossip frame",
            wire.len()
        )));
    }
    Ok(())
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
    /// For a removal tombstone, the base64 signing identity of the only member it is
    /// served to. Other members skip the announcement instead of a fetch they would be
    /// refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipient: Option<String>,
}

impl SyncMessage {
    /// Announces the blob whose SHA-256 hex digest is `blob_hash`, served by `provider` to
    /// every member, or to `recipient` alone for a removal tombstone.
    pub fn announce(
        version: u64,
        blob_hash: String,
        provider: iroh::EndpointId,
        recipient: Option<String>,
    ) -> Self {
        Self {
            version,
            blob_hash,
            provider: provider.to_string(),
            nonce: fastrand::u64(..),
            recipient,
        }
    }

    /// Whether the member with this base64 signing identity may fetch the announced blob.
    pub fn is_for(&self, signing_identity: &str) -> bool {
        self.recipient
            .as_deref()
            .is_none_or(|recipient| recipient == signing_identity)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_beyond_one_frame_is_refused_before_it_is_queued() {
        let wire = vec![0u8; MAX_SYNC_PAYLOAD_BYTES + 1];
        assert!(ensure_fits_one_frame(&wire[..MAX_SYNC_PAYLOAD_BYTES]).is_ok());
        assert!(ensure_fits_one_frame(&wire).is_err());
    }

    #[test]
    fn a_tombstone_announcement_is_only_for_its_recipient() {
        let provider = iroh::SecretKey::from_bytes(&[1u8; 32]).public();
        let team_blob = SyncMessage::announce(2, "digest".into(), provider, None);
        assert!(team_blob.is_for("member"));
        let tombstone = SyncMessage::announce(2, "digest".into(), provider, Some("removed".into()));
        assert!(tombstone.is_for("removed"));
        assert!(!tombstone.is_for("member"));
        // An announcement for every member carries no recipient on the wire.
        assert!(
            !serde_json::to_string(&team_blob)
                .unwrap()
                .contains("recipient")
        );
    }
}
