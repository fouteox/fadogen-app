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

// =============================================================================
// CREATION
// =============================================================================

/// Serializes `inner`, AGE-encrypts it for `recipients`, pads to the fixed
/// 4096-byte step, and wraps it in the outer `team.fadogen` file format. The single
/// source of truth for the padding/encoding invariants that [`decrypt_team_blob`]
/// mirrors on the way back, shared by the team-blob and tombstone producers.
fn seal_inner(inner: &TeamBlobInner, recipients: &[&str]) -> Result<String> {
    let inner_bytes = serde_json::to_vec(inner)
        .map_err(|e| TeamError::Crypto(format!("Failed to serialize inner: {e}")))?;
    let outer_encrypted = crypto::encrypt_for_recipients(&inner_bytes, recipients)?;
    let padded = crypto::pad_to_step(&outer_encrypted, 4096);
    let blob_file = TeamBlobFile {
        data: BASE64.encode(&padded),
    };
    serde_json::to_string_pretty(&blob_file)
        .map_err(|e| TeamError::Crypto(format!("Failed to serialize blob file: {e}")))
}

/// Creates a complete team blob file (outer AGE envelope).
///
/// `snapshot` is the Loro snapshot of the payload (built by [`super::crdt`]); it is
/// signed (together with the integrity-critical envelope fields, see [`signed_message`])
/// and stored as `raw_payload`. `members` selects the AGE recipients and must match the
/// membership encoded in `snapshot` and in the `authority.control_log` fold. `authority`
/// bundles the signing key (the current data key), control log, and version.
pub fn create_team_blob(
    members: &[TeamMember],
    snapshot: &[u8],
    authority: &BlobAuthority,
) -> Result<String> {
    let admin_pubkeys: Vec<&str> = members
        .iter()
        .filter(|m| m.role == TeamRole::Admin)
        .map(|m| m.public_key.as_str())
        .collect();

    if admin_pubkeys.is_empty() {
        return Err(TeamError::Crypto("At least one admin is required".into()));
    }

    let admin_envelope_bytes =
        crypto::encrypt_for_recipients(&authority.signing_key.to_bytes(), &admin_pubkeys)?;
    let admin_envelope = BASE64.encode(&admin_envelope_bytes);

    let signed_data = signed_message(
        authority.version,
        &admin_envelope,
        authority.control_log,
        snapshot,
    )?;
    let signature = crypto::sign(&signed_data, authority.signing_key);

    let inner = TeamBlobInner {
        signature: BASE64.encode(signature),
        version: authority.version,
        control_log: authority.control_log.to_vec(),
        raw_payload: BASE64.encode(snapshot),
        admin_envelope,
    };

    let all_pubkeys: Vec<&str> = members.iter().map(|m| m.public_key.as_str()).collect();
    seal_inner(&inner, &all_pubkeys)
}

/// Builds a one-shot "tombstone" blob addressed to a removed member.
///
/// Unlike [`create_team_blob`], the outer AGE envelope is encrypted ONLY for the
/// removed member (not the whole member list), and the payload carries no team
/// secrets, just the post-removal member list, which no longer contains the
/// removed member. Signed by the current data key and carrying the post-removal
/// control log (which includes the `RemoveMember`), it lets the removed member
/// authenticate their own eviction (decrypt + verify, then observe their absence from
/// the folded members) without gaining access to data they may no longer see.
pub fn create_tombstone_blob(
    removed_member_pubkey: &str,
    members: &[TeamMember],
    team_name: &str,
    authority: &BlobAuthority,
) -> Result<String> {
    let payload = TeamPayload {
        deployment_sites: vec![],
        site_secret_emissions: vec![],
        site_secret_incidents: vec![],
        retired_integrations: vec![],
        name: team_name.to_string(),
        description: None,
        topic_id: None,
        integrations: Vec::new(),
        servers: Vec::new(),
        members: members.to_vec(),
        rotation_generation: 0,
    };

    let snapshot = crdt::snapshot_from_payload(&payload)?;
    // The removed member is not an admin: there is no signing key to share.
    let admin_envelope = String::new();

    let signed_data = signed_message(
        authority.version,
        &admin_envelope,
        authority.control_log,
        &snapshot,
    )?;
    let signature = crypto::sign(&signed_data, authority.signing_key);

    let inner = TeamBlobInner {
        signature: BASE64.encode(signature),
        version: authority.version,
        control_log: authority.control_log.to_vec(),
        raw_payload: BASE64.encode(&snapshot),
        admin_envelope,
    };

    // Outer envelope addressed ONLY to the removed member.
    seal_inner(&inner, &[removed_member_pubkey])
}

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
mod tests {
    use super::*;
    use crate::domain::teams::control;

    fn make_test_payload(
        admin_pubkey: &str,
        member_pubkey: &str,
    ) -> (TeamPayload, Vec<TeamMember>) {
        let members = vec![
            TeamMember {
                public_key: admin_pubkey.to_string(),
                name: "Admin User".to_string(),
                role: TeamRole::Admin,
                added_at: "2025-01-01T00:00:00Z".to_string(),
                signing_identity: format!("id-{admin_pubkey}"),
            },
            TeamMember {
                public_key: member_pubkey.to_string(),
                name: "Regular Member".to_string(),
                role: TeamRole::Member,
                added_at: "2025-01-01T00:00:00Z".to_string(),
                signing_identity: format!("id-{member_pubkey}"),
            },
        ];

        let payload = TeamPayload {
            deployment_sites: vec![],
            site_secret_emissions: vec![],
            site_secret_incidents: vec![],
            retired_integrations: vec![],
            name: "Test Team".to_string(),
            description: Some("A test team".to_string()),
            topic_id: None,
            integrations: vec![],
            servers: vec![],
            members: members.clone(),
            rotation_generation: 0,
        };

        (payload, members)
    }

    fn make_member(pubkey: &str, name: &str, role: TeamRole) -> TeamMember {
        TeamMember {
            public_key: pubkey.to_string(),
            name: name.to_string(),
            role,
            added_at: "2025-01-01T00:00:00Z".to_string(),
            signing_identity: format!("id-{pubkey}"),
        }
    }

    /// Builds the signed Loro snapshot for a payload, the representation that
    /// `create_team_blob` now signs in place of raw JSON.
    fn snap(payload: &TeamPayload) -> Vec<u8> {
        crdt::snapshot_from_payload(payload).unwrap()
    }

    /// Bundles the signing key + control log into a [`BlobAuthority`]. The fold of the
    /// control log is the sole authority (data key, roles, members), so every blob these
    /// tests decrypt carries a realistic one built by [`control::test_support::control_log`].
    fn auth<'a>(
        signing_key: &'a ed25519_dalek::SigningKey,
        control_log: &'a [ControlOp],
        version: u64,
    ) -> BlobAuthority<'a> {
        BlobAuthority {
            signing_key,
            control_log,
            version,
        }
    }

    /// Builds a standard team blob signed by `sk` whose control log folds to `sk`'s
    /// verifying key (the data-key invariant the write path maintains), and returns it
    /// with its genesis anchor, the `(blob, trusted_genesis)` pair decrypt needs.
    fn team_blob(
        members: &[TeamMember],
        payload: &TeamPayload,
        sk: &ed25519_dalek::SigningKey,
        version: u64,
    ) -> (String, String) {
        let vk_b64 = crypto::verifying_key_to_base64(&sk.verifying_key());
        let log = control::test_support::control_log(members, &vk_b64);
        let anchor = control::test_support::genesis_hash(&log);
        let blob = create_team_blob(members, &snap(payload), &auth(sk, &log, version)).unwrap();
        (blob, anchor)
    }

    /// Opens a blob's outer AGE envelope and returns the raw inner structure, so
    /// a test can tamper with a field that rides outside the payload snapshot.
    fn open_inner(blob: &str, secret_key: &str) -> TeamBlobInner {
        let blob_file: TeamBlobFile = serde_json::from_str(blob).unwrap();
        let padded = BASE64.decode(&blob_file.data).unwrap();
        let outer = crypto::unpad_from_step(&padded).unwrap();
        let inner_bytes = crypto::decrypt(&outer, secret_key).unwrap();
        serde_json::from_slice(&inner_bytes).unwrap()
    }

    /// Re-seals a (possibly tampered) inner structure into a blob for `recipients`
    ///, i.e. what an attacker who can read the outer envelope would produce.
    fn reseal(inner: &TeamBlobInner, recipients: &[&str]) -> String {
        let inner_bytes = serde_json::to_vec(inner).unwrap();
        let outer = crypto::encrypt_for_recipients(&inner_bytes, recipients).unwrap();
        let padded = crypto::pad_to_step(&outer, 4096);
        serde_json::to_string(&TeamBlobFile {
            data: BASE64.encode(&padded),
        })
        .unwrap()
    }

    #[test]
    fn test_create_and_decrypt_team_blob() {
        let admin_secret = crypto::test_helpers::generate_secret_key();
        let admin_pubkey = crypto::test_helpers::get_public_key(&admin_secret);

        let member_secret = crypto::test_helpers::generate_secret_key();
        let member_pubkey = crypto::test_helpers::get_public_key(&member_secret);

        let (signing_key, _) = crypto::generate_signing_keypair().unwrap();
        let (payload, members) = make_test_payload(&admin_pubkey, &member_pubkey);
        let (blob, anchor) = team_blob(&members, &payload, &signing_key, 1);

        // Admin can decrypt and gets signing key
        let admin_result = decrypt_team_blob(&blob, &admin_secret, &anchor).unwrap();
        assert_eq!(admin_result.payload.name, "Test Team");
        assert!(admin_result.is_admin);
        assert!(admin_result.is_member);
        assert!(admin_result.team_signing_key.is_some());
        assert_eq!(admin_result.version, 1);

        // Member can decrypt but doesn't get signing key
        let member_result = decrypt_team_blob(&blob, &member_secret, &anchor).unwrap();
        assert_eq!(member_result.payload.name, "Test Team");
        assert!(!member_result.is_admin);
        assert!(member_result.is_member);
        assert!(member_result.team_signing_key.is_none());
        assert_eq!(member_result.version, 1);

        // Random key cannot decrypt
        let random_secret = crypto::test_helpers::generate_secret_key();
        assert!(decrypt_team_blob(&blob, &random_secret, &anchor).is_err());
    }

    /// The genesis anchor is the mandatory TOFU root: a blob whose genesis matches the
    /// pinned hash verifies; any other pinned hash is rejected (a re-rooted control
    /// plane). This is the control-plane successor of the old key-chain anchor.
    #[test]
    fn decrypt_requires_the_matching_genesis_anchor() {
        let admin_secret = crypto::test_helpers::generate_secret_key();
        let admin_pubkey = crypto::test_helpers::get_public_key(&admin_secret);

        let (signing_key, _) = crypto::generate_signing_keypair().unwrap();
        let members = vec![make_member(&admin_pubkey, "Admin", TeamRole::Admin)];
        let payload = TeamPayload {
            deployment_sites: vec![],
            site_secret_emissions: vec![],
            site_secret_incidents: vec![],
            retired_integrations: vec![],
            name: "Signed Team".to_string(),
            description: None,
            topic_id: None,
            integrations: vec![],
            servers: vec![],
            members: members.clone(),
            rotation_generation: 0,
        };
        let (blob, anchor) = team_blob(&members, &payload, &signing_key, 1);

        // Matching genesis anchor → succeeds.
        assert!(decrypt_team_blob(&blob, &admin_secret, &anchor).is_ok());

        // Any other pinned genesis → rejected (a forged re-root).
        let wrong_anchor = "ab".repeat(32);
        assert!(matches!(
            decrypt_team_blob(&blob, &admin_secret, &wrong_anchor),
            Err(TeamError::SignatureInvalid(_))
        ));
    }

    // =========================================================================
    // DATA-KEY ROTATION (control-plane `RotateDataKey`)
    // =========================================================================

    /// A real removal transition over ONE genesis-anchored log: A2 removes admin A1 and
    /// rotates the data key K1→K2 (a `RemoveMember(A1)` + `RotateDataKey(K2)` extending
    /// the v1 log). At v2 the fold drops A1 and establishes K2; the v2 blob is signed by
    /// K2 and addressed to the post-removal members only, so A1 (an outer recipient and
    /// member at v1) can no longer decrypt it.
    #[test]
    fn rotation_changes_the_data_key_and_drops_the_removed_admin() {
        use crate::domain::teams::control::op::{ControlOp, ControlOpKind};

        let a1_secret = crypto::test_helpers::generate_secret_key();
        let a1_pk = crypto::test_helpers::get_public_key(&a1_secret);
        let a2_secret = crypto::test_helpers::generate_secret_key();
        let a2_pk = crypto::test_helpers::get_public_key(&a2_secret);
        let m_secret = crypto::test_helpers::generate_secret_key();
        let m_pk = crypto::test_helpers::get_public_key(&m_secret);

        // Control-plane identities (A1 founder; A2 authors the removal + rotation).
        let (a1_id_sk, a1_id_vk) = crypto::signing_keypair_from_seed(&[11u8; 32]);
        let a1_id = crypto::verifying_key_to_base64(&a1_id_vk);
        let (a2_id_sk, a2_id_vk) = crypto::signing_keypair_from_seed(&[12u8; 32]);
        let a2_id = crypto::verifying_key_to_base64(&a2_id_vk);

        // Two data keys: K1 (v1) and K2 (after the rotation).
        let (sk1, vk1) = crypto::generate_signing_keypair().unwrap();
        let vk1_b64 = crypto::verifying_key_to_base64(&vk1);
        let (sk2, vk2) = crypto::generate_signing_keypair().unwrap();
        let vk2_b64 = crypto::verifying_key_to_base64(&vk2);

        let add = |sk: &ed25519_dalek::SigningKey, pk: &str, id: &str, role, parents| {
            ControlOp::signed(
                ControlOpKind::AddMember {
                    public_key: pk.to_string(),
                    signing_identity: id.to_string(),
                    role,
                },
                parents,
                sk,
            )
        };
        let rotate = |sk: &ed25519_dalek::SigningKey, vk: &str, parents| {
            ControlOp::signed(
                ControlOpKind::RotateDataKey {
                    new_team_vk: vk.to_string(),
                },
                parents,
                sk,
            )
        };

        // v1 log: A1 founds, adds A2 (admin) + M (member), rotates in K1.
        let g = add(&a1_id_sk, &a1_pk, &a1_id, TeamRole::Admin, vec![]);
        let add_a2 = add(
            &a1_id_sk,
            &a2_pk,
            &a2_id,
            TeamRole::Admin,
            control::fold::heads(std::slice::from_ref(&g)),
        );
        let add_m = add(
            &a1_id_sk,
            &m_pk,
            "id-m",
            TeamRole::Member,
            control::fold::heads(&[g.clone(), add_a2.clone()]),
        );
        let rot_k1 = rotate(
            &a1_id_sk,
            &vk1_b64,
            control::fold::heads(&[g.clone(), add_a2.clone(), add_m.clone()]),
        );
        let v1_log = vec![g.clone(), add_a2, add_m, rot_k1];
        let anchor = control::test_support::genesis_hash(&v1_log);

        // v1 blob is decryptable by A1 (a recipient + member at v1).
        let members_v1 = vec![
            make_member(&a1_pk, "A1", TeamRole::Admin),
            make_member(&a2_pk, "A2", TeamRole::Admin),
            make_member(&m_pk, "M", TeamRole::Member),
        ];
        let payload_v1 = TeamPayload {
            deployment_sites: vec![],
            site_secret_emissions: vec![],
            site_secret_incidents: vec![],
            retired_integrations: vec![],
            name: "Team".to_string(),
            description: None,
            topic_id: None,
            integrations: vec![],
            servers: vec![],
            members: members_v1.clone(),
            rotation_generation: 0,
        };
        let blob_v1 =
            create_team_blob(&members_v1, &snap(&payload_v1), &auth(&sk1, &v1_log, 1)).unwrap();
        let a1_v1 = decrypt_team_blob(&blob_v1, &a1_secret, &anchor).unwrap();
        assert!(a1_v1.is_member, "A1 is a member at v1");
        assert_eq!(a1_v1.team_verifying_key, vk1_b64, "v1 data key is K1");

        // v2: A2 removes A1 and rotates the data key to K2 (extending the SAME log).
        let remove_a1 = ControlOp::signed(
            ControlOpKind::RemoveMember {
                public_key: a1_pk.clone(),
            },
            control::fold::heads(&v1_log),
            &a2_id_sk,
        );
        let mut v2_log = v1_log;
        v2_log.push(remove_a1);
        let rot_k2 = rotate(&a2_id_sk, &vk2_b64, control::fold::heads(&v2_log));
        v2_log.push(rot_k2);

        let members_v2 = vec![
            make_member(&a2_pk, "A2", TeamRole::Admin),
            make_member(&m_pk, "M", TeamRole::Member),
        ];
        let payload_v2 = TeamPayload {
            deployment_sites: vec![],
            site_secret_emissions: vec![],
            site_secret_incidents: vec![],
            retired_integrations: vec![],
            members: members_v2.clone(),
            ..payload_v1
        };
        let blob_v2 =
            create_team_blob(&members_v2, &snap(&payload_v2), &auth(&sk2, &v2_log, 2)).unwrap();

        // A2 decrypts v2: admin, holds the new K2 signing key, sees K2 as the data key.
        let a2_v2 = decrypt_team_blob(&blob_v2, &a2_secret, &anchor).unwrap();
        assert!(a2_v2.is_admin && a2_v2.is_member);
        assert!(a2_v2.team_signing_key.is_some());
        assert_eq!(
            a2_v2.team_verifying_key, vk2_b64,
            "the rotation changed K1 → K2"
        );

        // The fold has genuinely dropped A1, and A1 (not a v2 recipient) cannot decrypt.
        assert!(
            control::fold::resolve(&v2_log)
                .state
                .member(&a1_pk)
                .is_none(),
            "the removed admin is gone from the fold"
        );
        assert!(
            decrypt_team_blob(&blob_v2, &a1_secret, &anchor).is_err(),
            "the removed admin can no longer decrypt the rotated blob"
        );
    }

    // =========================================================================
    // TOMBSTONE TESTS
    // =========================================================================

    #[test]
    fn tombstone_decryptable_only_by_removed_member_and_omits_them() {
        let admin_secret = crypto::test_helpers::generate_secret_key();
        let admin_pubkey = crypto::test_helpers::get_public_key(&admin_secret);
        let removed_secret = crypto::test_helpers::generate_secret_key();
        let removed_pubkey = crypto::test_helpers::get_public_key(&removed_secret);
        let outsider_secret = crypto::test_helpers::generate_secret_key();

        let (signing_key, verifying_key) = crypto::generate_signing_keypair().unwrap();
        let vk_b64 = crypto::verifying_key_to_base64(&verifying_key);

        // Post-removal members: only the admin remains.
        let members = vec![make_member(&admin_pubkey, "Admin", TeamRole::Admin)];
        let control_log = control::test_support::control_log(&members, &vk_b64);
        let anchor = control::test_support::genesis_hash(&control_log);

        let tombstone = create_tombstone_blob(
            &removed_pubkey,
            &members,
            "Team",
            &auth(&signing_key, &control_log, 2),
        )
        .unwrap();

        // The removed member can decrypt + verify and observes itself absent from the
        // fold (the authenticated eviction signal).
        let decrypted = decrypt_team_blob(&tombstone, &removed_secret, &anchor).unwrap();
        assert_eq!(decrypted.version, 2);
        assert!(
            !decrypted.is_member,
            "the removed member is absent from the fold"
        );
        assert!(!decrypted.is_admin);
        assert!(
            !decrypted
                .payload
                .members
                .iter()
                .any(|m| m.public_key == removed_pubkey)
        );
        assert!(decrypted.payload.integrations.is_empty());
        assert!(decrypted.payload.servers.is_empty());
        assert!(decrypted.team_signing_key.is_none());
        assert!(decrypted.payload.deployment_sites.is_empty());
        assert!(decrypted.payload.site_secret_emissions.is_empty());
        assert!(decrypted.payload.site_secret_incidents.is_empty());
        assert!(decrypted.payload.retired_integrations.is_empty());
        assert!(open_inner(&tombstone,&removed_secret).admin_envelope.is_empty());

        // A non-recipient cannot decrypt the tombstone (it leaks no team data).
        assert!(decrypt_team_blob(&tombstone, &outsider_secret, &anchor).is_err());
    }

    #[test]
    fn tombstone_requires_the_matching_genesis_anchor() {
        let admin_secret = crypto::test_helpers::generate_secret_key();
        let admin_pubkey = crypto::test_helpers::get_public_key(&admin_secret);
        let removed_secret = crypto::test_helpers::generate_secret_key();
        let removed_pubkey = crypto::test_helpers::get_public_key(&removed_secret);

        let (signing_key, verifying_key) = crypto::generate_signing_keypair().unwrap();
        let vk_b64 = crypto::verifying_key_to_base64(&verifying_key);
        let members = vec![make_member(&admin_pubkey, "Admin", TeamRole::Admin)];
        let control_log = control::test_support::control_log(&members, &vk_b64);

        let tombstone = create_tombstone_blob(
            &removed_pubkey,
            &members,
            "Team",
            &auth(&signing_key, &control_log, 2),
        )
        .unwrap();

        // A different pinned genesis fails the anchor check.
        assert!(decrypt_team_blob(&tombstone, &removed_secret, &"ab".repeat(32)).is_err());
    }

    // =========================================================================
    // SIGNATURE COVERAGE TESTS (defect #2)
    // =========================================================================

    /// A member who lacks the signing key tries the admin-demotion DoS: open the
    /// outer envelope, blank `admin_envelope` (locking every admin out of the
    /// signing key), and re-seal with the original signature. The extended
    /// signature now binds `admin_envelope`, so the tamper is rejected.
    #[test]
    fn blanking_admin_envelope_breaks_signature() {
        let admin_secret = crypto::test_helpers::generate_secret_key();
        let admin_pubkey = crypto::test_helpers::get_public_key(&admin_secret);
        let member_secret = crypto::test_helpers::generate_secret_key();
        let member_pubkey = crypto::test_helpers::get_public_key(&member_secret);

        let (sk, _) = crypto::generate_signing_keypair().unwrap();
        let (payload, members) = make_test_payload(&admin_pubkey, &member_pubkey);
        let (blob, anchor) = team_blob(&members, &payload, &sk, 1);

        // The untampered blob verifies for the member.
        assert!(decrypt_team_blob(&blob, &member_secret, &anchor).is_ok());

        let mut inner = open_inner(&blob, &member_secret);
        assert!(!inner.admin_envelope.is_empty());
        inner.admin_envelope = String::new();
        let tampered = reseal(&inner, &[&admin_pubkey, &member_pubkey]);

        assert!(matches!(
            decrypt_team_blob(&tampered, &member_secret, &anchor),
            Err(TeamError::SignatureInvalid(_))
        ));
    }

    /// The team signature binds `H(control_log)`, so a member cannot inject (or
    /// drop) a control-plane op under a valid signature, even one that is itself
    /// validly self-signed. This is the whole-set integrity that complements each
    /// op's own per-author signature.
    #[test]
    fn tampering_control_log_breaks_signature() {
        use crate::domain::teams::control::op::{ControlOp, ControlOpKind};

        let admin_secret = crypto::test_helpers::generate_secret_key();
        let admin_pubkey = crypto::test_helpers::get_public_key(&admin_secret);
        let member_secret = crypto::test_helpers::generate_secret_key();
        let member_pubkey = crypto::test_helpers::get_public_key(&member_secret);

        let (sk, vk) = crypto::generate_signing_keypair().unwrap();
        let vk_b64 = crypto::verifying_key_to_base64(&vk);
        let (payload, members) = make_test_payload(&admin_pubkey, &member_pubkey);
        let control_log = control::test_support::control_log(&members, &vk_b64);
        let anchor = control::test_support::genesis_hash(&control_log);
        let blob =
            create_team_blob(&members, &snap(&payload), &auth(&sk, &control_log, 1)).unwrap();

        // The member forges a perfectly valid op signed by THEIR OWN identity and
        // splices it into the log. The op self-verifies, but the team signature no
        // longer covers the mutated log → the blob is rejected before authority is
        // ever derived from it.
        let (attacker_sk, _) = crypto::signing_keypair_from_seed(&[42u8; 32]);
        let forged_op = ControlOp::signed(
            ControlOpKind::AddMember {
                public_key: member_pubkey.clone(),
                signing_identity: crypto::verifying_key_to_base64(&attacker_sk.verifying_key()),
                role: TeamRole::Admin,
            },
            control::fold::heads(&control_log),
            &attacker_sk,
        );
        assert!(forged_op.verify(), "the spliced op is itself well-signed");

        let mut inner = open_inner(&blob, &member_secret);
        let before = inner.control_log.len();
        inner.control_log.push(forged_op);
        assert_eq!(inner.control_log.len(), before + 1, "the op was spliced in");
        let tampered = reseal(&inner, &[&admin_pubkey, &member_pubkey]);

        assert!(matches!(
            decrypt_team_blob(&tampered, &member_secret, &anchor),
            Err(TeamError::SignatureInvalid(_))
        ));
    }

    // =========================================================================
    // FOLD-AUTHORITATIVE DECRYPT (P2.3a)
    // =========================================================================

    /// The current team data key is the one the control-plane fold establishes
    /// (`RotateDataKey`), so a blob whose control log carries NO data key has no
    /// authority to verify the payload against, decrypt must refuse it.
    #[test]
    fn decrypt_rejects_a_control_log_without_a_data_key() {
        use crate::domain::teams::control::op::ControlOpKind;

        let admin_secret = crypto::test_helpers::generate_secret_key();
        let admin_pk = crypto::test_helpers::get_public_key(&admin_secret);
        let (sk, _) = crypto::generate_signing_keypair().unwrap();
        let members = vec![make_member(&admin_pk, "Admin", TeamRole::Admin)];
        let payload = TeamPayload {
            deployment_sites: vec![],
            site_secret_emissions: vec![],
            site_secret_incidents: vec![],
            retired_integrations: vec![],
            name: "T".to_string(),
            description: None,
            topic_id: None,
            integrations: vec![],
            servers: vec![],
            members: members.clone(),
            rotation_generation: 0,
        };

        // A genesis-only control log: the founder self-adds, but nothing rotates a
        // data key into being.
        let (id_sk, id_vk) = crypto::signing_keypair_from_seed(&[3u8; 32]);
        let genesis = ControlOp::signed(
            ControlOpKind::AddMember {
                public_key: admin_pk.clone(),
                signing_identity: crypto::verifying_key_to_base64(&id_vk),
                role: TeamRole::Admin,
            },
            vec![],
            &id_sk,
        );
        let control_log = vec![genesis];
        let anchor = control::test_support::genesis_hash(&control_log);
        let blob =
            create_team_blob(&members, &snap(&payload), &auth(&sk, &control_log, 1)).unwrap();

        assert!(
            decrypt_team_blob(&blob, &admin_secret, &anchor).is_err(),
            "a control log without a data key has no authority to verify against"
        );
    }

    /// The data key the fold establishes is the one the payload signature is verified
    /// against. A blob whose `RotateDataKey` names a different key than the one that
    /// actually signed it is rejected, the signature fails against the folded key.
    #[test]
    fn decrypt_rejects_a_fold_data_key_that_disagrees_with_the_signing_key() {
        let admin_secret = crypto::test_helpers::generate_secret_key();
        let admin_pk = crypto::test_helpers::get_public_key(&admin_secret);
        let (sk, _) = crypto::generate_signing_keypair().unwrap();
        let (_, other_vk) = crypto::generate_signing_keypair().unwrap();
        let other_vk_b64 = crypto::verifying_key_to_base64(&other_vk);
        let members = vec![make_member(&admin_pk, "Admin", TeamRole::Admin)];
        let payload = TeamPayload {
            deployment_sites: vec![],
            site_secret_emissions: vec![],
            site_secret_incidents: vec![],
            retired_integrations: vec![],
            name: "T".to_string(),
            description: None,
            topic_id: None,
            integrations: vec![],
            servers: vec![],
            members: members.clone(),
            rotation_generation: 0,
        };

        // The control log rotates to OTHER key, but the blob is signed with `sk`.
        let control_log = control::test_support::control_log(&members, &other_vk_b64);
        let anchor = control::test_support::genesis_hash(&control_log);
        let blob =
            create_team_blob(&members, &snap(&payload), &auth(&sk, &control_log, 1)).unwrap();

        assert!(
            decrypt_team_blob(&blob, &admin_secret, &anchor).is_err(),
            "the payload signature must verify against the folded data key"
        );
    }

    /// C2 (#4 containment) at the decrypt boundary: a `RotateDataKey` authored by a
    /// NON-admin is rejected by the fold, so it never establishes a data key. The
    /// attacker's forged rotation therefore has no authority and the blob is refused,
    /// the decrypt-level manifestation of `fold::non_admin_rotate_data_key_is_rejected`.
    #[test]
    fn decrypt_rejects_a_data_key_forged_by_a_non_admin() {
        use crate::domain::teams::control::op::ControlOpKind;

        let admin_secret = crypto::test_helpers::generate_secret_key();
        let admin_pk = crypto::test_helpers::get_public_key(&admin_secret);
        let m_secret = crypto::test_helpers::generate_secret_key();
        let m_pk = crypto::test_helpers::get_public_key(&m_secret);

        // The attacker rotates the data key to a key they control and signs the blob
        // with it.
        let (evil_sk, evil_vk) = crypto::generate_signing_keypair().unwrap();
        let evil_vk_b64 = crypto::verifying_key_to_base64(&evil_vk);

        let (admin_id_sk, admin_id_vk) = crypto::signing_keypair_from_seed(&[1u8; 32]);
        let admin_id = crypto::verifying_key_to_base64(&admin_id_vk);
        let (m_id_sk, m_id_vk) = crypto::signing_keypair_from_seed(&[2u8; 32]);
        let m_id = crypto::verifying_key_to_base64(&m_id_vk);

        let genesis = ControlOp::signed(
            ControlOpKind::AddMember {
                public_key: admin_pk.clone(),
                signing_identity: admin_id,
                role: TeamRole::Admin,
            },
            vec![],
            &admin_id_sk,
        );
        let add_m = ControlOp::signed(
            ControlOpKind::AddMember {
                public_key: m_pk.clone(),
                signing_identity: m_id,
                role: TeamRole::Member,
            },
            control::fold::heads(std::slice::from_ref(&genesis)),
            &admin_id_sk,
        );
        // The non-admin member forges the data-key rotation.
        let forged = ControlOp::signed(
            ControlOpKind::RotateDataKey {
                new_team_vk: evil_vk_b64.clone(),
            },
            control::fold::heads(&[genesis.clone(), add_m.clone()]),
            &m_id_sk,
        );
        let control_log = vec![genesis, add_m, forged];
        // The shared genesis IS the pinned anchor, the attack is a same-genesis forged
        // op, not a re-root, so the anchor check passes and the fold must reject it.
        let anchor = control::test_support::genesis_hash(&control_log);

        let members = vec![
            make_member(&admin_pk, "Admin", TeamRole::Admin),
            make_member(&m_pk, "M", TeamRole::Member),
        ];
        let payload = TeamPayload {
            deployment_sites: vec![],
            site_secret_emissions: vec![],
            site_secret_incidents: vec![],
            retired_integrations: vec![],
            name: "T".to_string(),
            description: None,
            topic_id: None,
            integrations: vec![],
            servers: vec![],
            members: members.clone(),
            rotation_generation: 0,
        };
        let blob =
            create_team_blob(&members, &snap(&payload), &auth(&evil_sk, &control_log, 1)).unwrap();

        assert!(
            decrypt_team_blob(&blob, &admin_secret, &anchor).is_err(),
            "a non-admin's forged RotateDataKey gains no authority, so the blob is refused"
        );
    }

    /// `is_admin` is the fold's verdict, NOT admin-envelope decryptability. A blob whose
    /// data-plane member list marks M an admin (so M is an admin-envelope recipient and
    /// receives the signing key) while the CONTROL LOG folds M as a plain Member must
    /// surface `is_admin == false`, the fold is authoritative.
    #[test]
    fn decrypt_derives_is_admin_from_the_fold_not_the_envelope() {
        let admin_secret = crypto::test_helpers::generate_secret_key();
        let admin_pk = crypto::test_helpers::get_public_key(&admin_secret);
        let m_secret = crypto::test_helpers::generate_secret_key();
        let m_pk = crypto::test_helpers::get_public_key(&m_secret);

        let (sk, vk) = crypto::generate_signing_keypair().unwrap();
        let vk_b64 = crypto::verifying_key_to_base64(&vk);

        // CONTROL LOG: M folds as a plain Member.
        let log_members = vec![
            make_member(&admin_pk, "Admin", TeamRole::Admin),
            make_member(&m_pk, "M", TeamRole::Member),
        ];
        let control_log = control::test_support::control_log(&log_members, &vk_b64);
        let anchor = control::test_support::genesis_hash(&control_log);

        // DATA-PLANE member list: M is marked Admin, so M joins the admin envelope and
        // receives the signing key, the divergence under test.
        let dataplane = vec![
            make_member(&admin_pk, "Admin", TeamRole::Admin),
            make_member(&m_pk, "M", TeamRole::Admin),
        ];
        let payload = TeamPayload {
            deployment_sites: vec![],
            site_secret_emissions: vec![],
            site_secret_incidents: vec![],
            retired_integrations: vec![],
            name: "T".to_string(),
            description: None,
            topic_id: None,
            integrations: vec![],
            servers: vec![],
            members: dataplane.clone(),
            rotation_generation: 0,
        };
        let blob =
            create_team_blob(&dataplane, &snap(&payload), &auth(&sk, &control_log, 1)).unwrap();

        let dt = decrypt_team_blob(&blob, &m_secret, &anchor).unwrap();
        assert!(
            dt.team_signing_key.is_some(),
            "M is an admin-envelope recipient (data-plane Admin) and holds the key"
        );
        assert!(
            !dt.is_admin,
            "but the fold (Member) is authoritative, so is_admin is false"
        );
    }

    // NOTE (#4 eclipse / anti-rollback): the historical `eclipse_4_…` RED test that
    // lived here asserted standalone-decrypt REJECTION of a removed admin's
    // same-genesis forged rotation by a never-informed peer, which is impossible
    // (no peer can reject a removal it has no proof of; see ADR 0006/0007). It was
    // retired in favor of the achievable, and now enforced
    //, properties: containment for informed peers (`fold` remove-wins +
    // `decrypt_rejects_a_data_key_forged_by_a_non_admin` above) and RECOVERY for
    // eclipsed peers (`listener::eclipse_recovery_reconverges_onto_the_survivors_branch`,
    // the C1 regression test).
}
