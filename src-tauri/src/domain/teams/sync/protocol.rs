//! Wire format for P2P sync messages.

use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use ed25519_dalek::{SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};

use crate::domain::teams::crypto;

/// Largest gossip frame the transport accepts, framing included.
pub const MAX_SYNC_MESSAGE_BYTES: usize = 65_536;

/// Largest serialized gossip message that still fits one frame. The margin covers
/// what iroh-gossip wraps around a payload: message ids, enum tags and length
/// prefixes.
pub const MAX_SYNC_PAYLOAD_BYTES: usize = MAX_SYNC_MESSAGE_BYTES - 1_024;

/// Largest team blob a write that adds records to the team may persist. Member
/// removals, incident declarations and credential rotations are never refused, and the
/// listener merges offline branches whatever their size, so the blobs peers fetch reach
/// far beyond it.
pub const TEAM_BLOB_GROWTH_BUDGET_BYTES: usize = 8 * 1024 * 1024;

/// Largest team blob a device fetches from a peer or accepts in an invitation: 32 growth
/// budgets, so that the union of that many offline branches, or of fewer branches with
/// the writes never refused on top, still reaches every peer. A larger union stays on
/// the device that merged it, which logs that peers cannot fetch it.
pub const MAX_TEAM_BLOB_BYTES: usize = 32 * TEAM_BLOB_GROWTH_BUDGET_BYTES;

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

/// Domain separation tag of the message a member signs to announce a blob.
const ANNOUNCEMENT_TAG: &[u8] = b"fadogen/team-announcement/1";

/// Gossip announcement of a team blob, signed by the member announcing it. The blob itself
/// travels point to point over [`super::blob_transfer::TEAM_BLOB_ALPN`], so this message
/// stays a few hundred bytes whatever the team holds.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncMessage {
    /// Team the announcement is for, so that it means nothing on another team's topic.
    pub team_id: String,
    /// Orders this announcement among those of its provider: the announcing device signs a
    /// strictly growing sequence, whereas the version of a blob may go back.
    pub sequence: u64,
    /// Version of the announced blob, which the listener checks against the version the
    /// fetched blob authenticates.
    pub version: u64,
    /// SHA-256 hex digest of the complete TeamBlobFile JSON, which the receiver fetches
    /// and verifies against it.
    pub blob_hash: String,
    /// Length of the announced blob in bytes.
    pub size: u64,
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
    /// Base64 control-plane signing identity of the member announcing the blob.
    pub signer: String,
    /// Base64 Ed25519 signature of `signer` over every other field.
    pub signature: String,
}

/// The blob an announcement names: its version, its SHA-256 hex digest and its size.
#[derive(Debug, Clone)]
pub struct AnnouncedBlob {
    pub version: u64,
    pub blob_hash: String,
    pub size: usize,
}

impl SyncMessage {
    /// Announces, as the member signing with `signer`, the `blob` of `team_id` under the
    /// `sequence` of this device, served by `provider` to every member, or to `recipient`
    /// alone for a removal tombstone.
    pub fn announce(
        team_id: &str,
        sequence: u64,
        blob: AnnouncedBlob,
        provider: iroh::EndpointId,
        recipient: Option<String>,
        signer: &SigningKey,
    ) -> Self {
        let mut announcement = Self {
            team_id: team_id.to_string(),
            sequence,
            version: blob.version,
            blob_hash: blob.blob_hash,
            size: blob.size as u64,
            provider: provider.to_string(),
            nonce: fastrand::u64(..),
            recipient,
            signer: crypto::verifying_key_to_base64(&signer.verifying_key()),
            signature: String::new(),
        };
        announcement.signature =
            BASE64.encode(crypto::sign(&announcement.signed_message(), signer));
        announcement
    }

    /// The signing identity that signed this announcement for `team_id`, or `None` when it
    /// names another team or its signature does not verify.
    pub fn verified_signer(&self, team_id: &str) -> Option<VerifyingKey> {
        if self.team_id != team_id {
            return None;
        }
        let signer = crypto::verifying_key_from_base64(&self.signer).ok()?;
        let signature: [u8; 64] = BASE64.decode(&self.signature).ok()?.try_into().ok()?;
        crypto::verify_signature(&self.signed_message(), &signature, &signer).then_some(signer)
    }

    /// Whether the member with this base64 signing identity may fetch the announced blob.
    pub fn is_for(&self, signing_identity: &str) -> bool {
        self.recipient
            .as_deref()
            .is_none_or(|recipient| recipient == signing_identity)
    }

    /// The SHA-256 digest `blob_hash` spells, when it is 64 lowercase hexadecimal digits.
    pub fn digest(&self) -> Option<[u8; 32]> {
        let lowercase_hex = self
            .blob_hash
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
        if self.blob_hash.len() != 64 || !lowercase_hex {
            return None;
        }
        hex::decode(&self.blob_hash).ok()?.try_into().ok()
    }

    /// The endpoint named as the provider, when it parses as one.
    pub fn provider_id(&self) -> Option<iroh::EndpointId> {
        self.provider.parse().ok()
    }

    /// What the signer signs: the domain tag, then each field but the signature, prefixed
    /// with its length so that no two announcements encode alike.
    fn signed_message(&self) -> Vec<u8> {
        let recipient = self.recipient.as_deref();
        let mut message = ANNOUNCEMENT_TAG.to_vec();
        for field in [
            self.team_id.as_bytes(),
            &self.sequence.to_be_bytes(),
            &self.version.to_be_bytes(),
            self.blob_hash.as_bytes(),
            &self.size.to_be_bytes(),
            self.provider.as_bytes(),
            &self.nonce.to_be_bytes(),
            &[u8::from(recipient.is_some())],
            recipient.unwrap_or_default().as_bytes(),
            self.signer.as_bytes(),
        ] {
            message.extend_from_slice(&(field.len() as u64).to_be_bytes());
            message.extend_from_slice(field);
        }
        message
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider(seed: u8) -> iroh::EndpointId {
        iroh::SecretKey::from_bytes(&[seed; 32]).public()
    }

    /// An announcement under sequence 7 of a 5-byte blob at version 2, whose SHA-256 hex
    /// digest is `blob_hash`.
    fn announcement(blob_hash: &str, recipient: Option<String>) -> SyncMessage {
        let blob = AnnouncedBlob {
            version: 2,
            blob_hash: blob_hash.to_string(),
            size: 5,
        };
        let signer = SigningKey::from_bytes(&[3; 32]);
        SyncMessage::announce("team", 7, blob, provider(1), recipient, &signer)
    }

    #[test]
    fn a_message_beyond_one_frame_is_refused_before_it_is_queued() {
        let wire = vec![0u8; MAX_SYNC_PAYLOAD_BYTES + 1];
        assert!(ensure_fits_one_frame(&wire[..MAX_SYNC_PAYLOAD_BYTES]).is_ok());
        assert!(ensure_fits_one_frame(&wire).is_err());
    }

    #[test]
    fn a_signed_announcement_verifies_only_unaltered_and_for_its_team() {
        let signer = SigningKey::from_bytes(&[3; 32]);
        let announcement = announcement("digest", None);
        assert_eq!(
            announcement.verified_signer("team"),
            Some(signer.verifying_key())
        );
        assert_eq!(announcement.verified_signer("another team"), None);
        let another_identity =
            crypto::verifying_key_to_base64(&SigningKey::from_bytes(&[4; 32]).verifying_key());
        for altered in [
            SyncMessage {
                sequence: 8,
                ..announcement.clone()
            },
            SyncMessage {
                version: 3,
                ..announcement.clone()
            },
            SyncMessage {
                blob_hash: "another digest".into(),
                ..announcement.clone()
            },
            SyncMessage {
                size: 6,
                ..announcement.clone()
            },
            SyncMessage {
                provider: provider(2).to_string(),
                ..announcement.clone()
            },
            SyncMessage {
                nonce: announcement.nonce.wrapping_add(1),
                ..announcement.clone()
            },
            SyncMessage {
                recipient: Some(String::new()),
                ..announcement.clone()
            },
            SyncMessage {
                signer: another_identity,
                ..announcement.clone()
            },
        ] {
            assert_eq!(altered.verified_signer("team"), None, "{altered:?}");
        }
    }

    #[test]
    fn an_announcement_names_a_digest_of_64_lowercase_hexadecimal_digits() {
        let digest = crypto::sha256(b"blob");
        let named = |blob_hash: String| announcement(&blob_hash, None).digest();
        assert_eq!(named(hex::encode(digest)), Some(digest));
        assert_eq!(named(hex::encode(digest).to_uppercase()), None);
        assert_eq!(named(hex::encode(&digest[..31])), None);
        assert_eq!(named("digest".into()), None);
    }

    #[test]
    fn a_tombstone_announcement_is_only_for_its_recipient() {
        let team_blob = announcement("digest", None);
        assert!(team_blob.is_for("member"));
        let tombstone = announcement("digest", Some("removed".into()));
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
