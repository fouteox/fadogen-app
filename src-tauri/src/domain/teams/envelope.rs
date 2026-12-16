//! Double-envelope team blob format with Ed25519 signatures.
//!
//! Outer envelope: AGE-encrypted for all members.
//! Inner envelope: AGE-encrypted team signing key for admins only.

use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use serde::{Deserialize, Serialize};

use super::control::{self, op::ControlOp};
use super::error::{Result, TeamError};
use super::model::{Integration, Server, TeamMember, TeamRole};
use super::{crdt, crypto};

// =============================================================================
// FILE STRUCTURES
// =============================================================================

/// The inner structure (serialized before outer AGE encryption).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamBlobInner {
    /// Ed25519 signature (Base64) over [`signed_message`], made by the current team
    /// data key, the key the control log's latest `RotateDataKey` establishes.
    pub signature: String,
    /// Version counter, starting at 1. A write raises it, while adopting another branch may
    /// lower it, so it orders neither announcements, which the sequence of their provider
    /// orders, nor CRDT merges, which version vectors decide. Authority is the control-plane
    /// fold, and an unmergeable divergence reads the version only to break a tie between
    /// rotation generations.
    pub version: u64,
    /// Author-signed control-plane operation log (the membership/rotation op-DAG,
    /// see [`super::control`]). Bound by the team signature ([`signed_message`]) so
    /// the op set is tamper-evident as a whole, on top of each op's own signature.
    /// **The sole source of team authority:** [`decrypt_team_blob`] folds it
    /// ([`control::fold::resolve`]) to establish the current data key (which verifies
    /// the payload signature), the caller's admin role, and membership; its parentless
    /// genesis op is the pinned TOFU anchor. `#[serde(default)]` so a blob written
    /// before this field hydrates to an empty log (which folds to no data key and is
    /// cleanly rejected).
    #[serde(default)]
    pub control_log: Vec<ControlOp>,
    /// Base64-encoded Loro snapshot bytes, the canonical, signed payload
    /// representation. The readable [`TeamPayload`] is hydrated from it on
    /// decrypt; conflict resolution is `LoroDoc::import` of the snapshot.
    pub raw_payload: String,
    /// AGE-encrypted team signing key for admins only (Base64-encoded).
    pub admin_envelope: String,
}

/// The outer file format (team.fadogen).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamBlobFile {
    /// Base64-encoded AGE-encrypted TeamBlobInner.
    pub data: String,
}

/// Decrypted team payload.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamPayload {
    pub name: String,
    pub description: Option<String>,
    /// Gossip topic ID (hex 32 bytes). Present once P2P sync is enabled.
    pub topic_id: Option<String>,
    pub integrations: Vec<Integration>,
    pub servers: Vec<Server>,
    pub deployment_sites: Vec<crate::domain::servers::deployment::shared::DeploymentSite>,
    pub site_secret_emissions: Vec<crate::domain::servers::deployment::secrets::SecretEmission>,
    pub site_secret_incidents: Vec<crate::domain::servers::deployment::secrets::SecretIncident>,
    /// VPS provider integrations this team deleted, recorded append-only like incidents.
    pub retired_integrations: Vec<crate::domain::teams::model::RetiredIntegration>,
    pub members: Vec<TeamMember>,
    /// Monotonic rotation generation, incremented on **every** member removal. A
    /// removed member's access to the real provider tokens / SSH keys outlives the
    /// crypto key rotation, so each removal demands those credentials be re-rotated.
    /// A credential is exposed while its own `rotated_generation` is behind this;
    /// the per-credential [`RotationStatus`](super::model::RotationStatus) and the
    /// team's `rotation_required` are derived from the comparison. Backed by a
    /// CRDT counter (see [`super::crdt`]) so concurrent removals accumulate rather
    /// than collide.
    #[serde(default)]
    pub rotation_generation: u64,
}

/// Complete decrypted result.
#[derive(Debug, Clone)]
pub struct DecryptedTeam {
    pub payload: TeamPayload,
    /// The verified Loro snapshot bytes that `payload` was hydrated from. Carried
    /// so the sync layer can compare/merge CRDT histories without re-decoding.
    pub snapshot: Vec<u8>,
    /// Whether our age public key is an **admin** in the control-plane fold (the signed
    /// role, not admin-envelope decryptability).
    pub is_admin: bool,
    /// Whether our age public key is a **member** at all in the control-plane fold.
    /// `false` on a tombstone (we decrypt it but are absent from the fold), the
    /// authenticated eviction signal.
    pub is_member: bool,
    pub version: u64,
    /// The current team data key (Base64 Ed25519 verifying key) the fold establishes,
    /// the key that verified this blob's payload signature. Used by the listener merge
    /// to pick the side holding the authoritative signing key.
    pub team_verifying_key: String,
    pub team_signing_key: Option<String>,
    /// The verified control-plane op log carried in the blob. Its fold
    /// ([`control::fold::resolve`]) is the sole source of authority for the current
    /// data key, roles, and membership; the write path carries and extends it, and the
    /// listener unions it across merges.
    pub control_log: Vec<ControlOp>,
}

impl DecryptedTeam {
    /// Returns the signing key or an error if the user is not an admin.
    pub fn require_signing_key(&self) -> Result<&str> {
        self.team_signing_key
            .as_deref()
            .ok_or_else(|| TeamError::NotAdmin("Admin signing key not available".to_string()))
    }
}

/// The authenticated authority inputs of a team blob beyond the payload, plus the
/// monotonic version. `signing_key` is the current team data key; its public half MUST
/// equal the data key the `control_log` folds to ([`control::fold`]'s `data_key`), the
/// invariant the write path maintains (a `RotateDataKey` op is emitted with every new
/// signing key) and that [`decrypt_team_blob`] relies on. Shared by [`create_team_blob`]
/// and [`create_tombstone_blob`].
pub struct BlobAuthority<'a> {
    pub signing_key: &'a ed25519_dalek::SigningKey,
    pub control_log: &'a [ControlOp],
    pub version: u64,
}

// =============================================================================
// SIGNED MESSAGE
// =============================================================================

/// Builds the deterministic message the team data key signs.
///
/// Beyond `version` and the payload `snapshot`, it binds the two security-critical
/// fields that otherwise ride UNSIGNED in [`TeamBlobInner`]: the admin envelope and
/// the control log. Binding `H(admin_envelope)` makes it tamper-evident, a member who
/// lacks the signing key can no longer blank it (which would lock every admin out of
/// the signing key). Binding `H(control_log)` makes the op set tamper-evident as a
/// whole (a member cannot add or drop ops under a valid team signature), complementing
/// each op's own per-author signature.
///
/// Layout (fixed-size fields first, so the concatenation is unambiguous):
/// `version_be(8) || H(admin_envelope)(32) || H(control_log)(32) || snapshot`. The
/// signing key itself is not bound (the signature IS by that key, and its authority
/// comes from the folded `RotateDataKey`, so a redundant verifying-key field is gone).
fn signed_message(
    version: u64,
    admin_envelope_b64: &str,
    control_log: &[ControlOp],
    snapshot: &[u8],
) -> Result<Vec<u8>> {
    let control_log_json = serde_json::to_vec(control_log)
        .map_err(|e| TeamError::Crypto(format!("Failed to serialize control log: {e}")))?;

    let mut msg = Vec::with_capacity(8 + 32 + 32 + snapshot.len());
    msg.extend_from_slice(&version.to_be_bytes());
    msg.extend_from_slice(&crypto::sha256(admin_envelope_b64.as_bytes()));
    msg.extend_from_slice(&crypto::sha256(&control_log_json));
    msg.extend_from_slice(snapshot);
    Ok(msg)
}

mod creation;
pub use creation::{create_team_blob, create_tombstone_blob};
// =============================================================================
// DECRYPTION
// =============================================================================

/// Opens a blob's outer AGE envelope with the user's secret key and parses the inner
/// structure. The shared parse/decrypt step of [`decrypt_team_blob`] (full
/// authority verification) and [`peek_genesis`] (first-contact anchor bootstrap).
fn decrypt_inner(content: &str, secret_key: &str) -> Result<TeamBlobInner> {
    let blob_file: TeamBlobFile = serde_json::from_str(content)
        .map_err(|e| TeamError::Crypto(format!("Failed to parse team.fadogen: {e}")))?;

    let padded = BASE64
        .decode(&blob_file.data)
        .map_err(|e| TeamError::Crypto(format!("Base64 decode error: {e}")))?;

    let outer_encrypted = crypto::unpad_from_step(&padded)?;
    let inner_bytes = crypto::decrypt(&outer_encrypted, secret_key)?;

    serde_json::from_slice(&inner_bytes)
        .map_err(|e| TeamError::Crypto(format!("Failed to parse inner: {e}")))
}

/// Decrypts a team blob, deriving ALL team authority from the genesis-anchored
/// control-plane fold, the sole source of truth (closing defect #4).
///
/// `trusted_genesis` is the pinned hash of the team's immutable genesis op (the
/// control-plane TOFU anchor); it is MANDATORY (no fail-open, the eclipse defense's
/// counterpart of #5). The blob's genesis op must equal it, so a removed admin cannot
/// re-root the control plane under a key we never trusted. From the fold then come: the
/// current data key (the latest authorized `RotateDataKey`, the key that verifies the
/// payload signature; a removed admin holds the old shared key but not the surviving
/// admins' individual identity keys, so cannot author one), `is_admin`/`is_member`
/// (the signed role keyed by our age public key, not admin-envelope decryptability),
/// and membership. The data signing key is still delivered to current admins via the
/// admin envelope.
///
/// Honest target (§2): a peer that already pinned the genesis rejects a re-rooted
/// forgery immediately; an eclipsed peer that transiently adopted a same-genesis
/// forked branch re-converges on reconnect, the fold's remove-wins invalidates the
/// removed admin's concurrent ops and the listener's fork-authority gate refuses the
/// losing branch thereafter (`listener::fork_authority`).
pub fn decrypt_team_blob(
    content: &str,
    secret_key: &str,
    trusted_genesis: &str,
) -> Result<DecryptedTeam> {
    let inner = decrypt_inner(content, secret_key)?;

    // Control-plane TOFU anchor: the blob's genesis op must be the pinned one. A forged
    // re-root (a removed admin minting their own genesis) carries a different genesis
    // hash and is rejected here, before any authority is derived.
    let genesis = control::fold::genesis(&inner.control_log)
        .ok_or_else(|| TeamError::SignatureInvalid("Blob has no unique genesis op".into()))?;
    if genesis.id().to_hex() != trusted_genesis {
        return Err(TeamError::SignatureInvalid(
            "Control-plane genesis does not match the pinned anchor".into(),
        ));
    }

    // Fold the (genesis-anchored) control plane → current data key + roles + members.
    let resolution = control::fold::resolve(&inner.control_log);
    let data_key = resolution.state.data_key().ok_or_else(|| {
        TeamError::SignatureInvalid("Control log establishes no current data key".into())
    })?;

    let snapshot = BASE64
        .decode(&inner.raw_payload)
        .map_err(|e| TeamError::Crypto(format!("Invalid raw_payload base64: {e}")))?;

    // The payload signature is verified against the folded data key, its authority.
    let verifying_key = crypto::verifying_key_from_base64(data_key)?;
    let signed_data = signed_message(
        inner.version,
        &inner.admin_envelope,
        &inner.control_log,
        &snapshot,
    )?;

    let sig_bytes = BASE64
        .decode(&inner.signature)
        .map_err(|e| TeamError::Crypto(format!("Invalid signature base64: {e}")))?;
    let sig_array: [u8; 64] = sig_bytes
        .try_into()
        .map_err(|_| TeamError::SignatureInvalid("Signature must be 64 bytes".into()))?;

    if !crypto::verify_signature(&signed_data, &sig_array, &verifying_key) {
        return Err(TeamError::SignatureInvalid(
            "Ed25519 signature verification failed".into(),
        ));
    }

    let payload = crdt::hydrate(&snapshot)?;

    // Authority of our role + membership comes from the fold, keyed by our age key.
    let self_public_key = crypto::public_key_from_secret(secret_key)?;
    let me = resolution.state.member(&self_public_key);
    let is_member = me.is_some();
    let is_admin = me.is_some_and(|m| m.role == TeamRole::Admin);

    // The team data signing key is still delivered to current admins via the admin
    // envelope; it is `Some` iff this blob's envelope was sealed for us.
    let admin_envelope_bytes = BASE64
        .decode(&inner.admin_envelope)
        .map_err(|e| TeamError::Crypto(format!("Invalid admin envelope base64: {e}")))?;

    let team_signing_key = match crypto::decrypt(&admin_envelope_bytes, secret_key) {
        Ok(sk_bytes) => Some(BASE64.encode(&sk_bytes)),
        Err(_) => None,
    };

    Ok(DecryptedTeam {
        payload,
        snapshot,
        is_admin,
        is_member,
        version: inner.version,
        team_verifying_key: data_key.to_string(),
        team_signing_key,
        control_log: inner.control_log,
    })
}

/// First-contact bootstrap of the genesis anchor: opens the (channel-authenticated)
/// blob and returns the hash of its genesis op, to be pinned as `trusted_genesis`.
///
/// Used only where trust comes from the transport, not a prior pin, the invitee
/// reading an invite blob over the SAS-verified QUIC channel. Unlike
/// [`decrypt_team_blob`] it does NOT verify the payload signature; the caller pins the
/// returned hash and then calls `decrypt_team_blob` with it for the full verification.
/// (Backup import does not use this, it trusts the `trusted_genesis_hash` already
/// carried in the user's own backup.)
pub fn peek_genesis(content: &str, secret_key: &str) -> Result<String> {
    let inner = decrypt_inner(content, secret_key)?;
    control::fold::genesis(&inner.control_log)
        .map(|g| g.id().to_hex())
        .ok_or_else(|| TeamError::Crypto("Blob has no genesis op to anchor".into()))
}

#[cfg(test)]
mod tests;
