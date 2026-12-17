//! Author-signed control-plane operations, the membership/rotation op-DAG.
//!
//! Each [`ControlOp`] is an immutable, content-addressed node of a hash-linked DAG
//! (ADR 0006). Unlike the now-removed data-plane key chain
//!, which was auto-certified by a *shared* team key every admin held, every control
//! op is signed by the acting member's **individual** signing identity (the per-member
//! Ed25519 key derived in P0, [`crate::domain::identity::service::derive_signing_identity_seed`]),
//! material a removed admin does not possess. Children reference their parents by
//! content hash, so the log is a tamper-evident DAG.
//!
//! Scope: the structure, its content hash, the per-author signature, and
//! verification. The deterministic fold + authorization policy live in
//! [`super::fold`]. As of the P2.3 cutover the log is the **SOLE source of team
//! authority**: it is populated with the genesis self-add plus the membership/rotation
//! ops produced on every mutation
//! ([`TeamService::extend_control_log`](crate::domain::teams::service::TeamService)),
//! its unique parentless genesis op is the control-plane TOFU anchor pinned at
//! create/join (`trusted_genesis_hash`) and enforced inside
//! [`decrypt_team_blob`](crate::domain::teams::envelope::decrypt_team_blob), and that
//! decrypt folds it via [`super::fold::resolve`] for the current data key (which
//! verifies the payload signature), the members and their roles.

use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error as _};

use crate::domain::teams::crypto;
use crate::domain::teams::error::{Result, TeamError};
use crate::domain::teams::model::TeamRole;

/// Domain-separation tag mixed into every op's signed/hashed preimage so a control
/// op can never collide with another signed structure in the app (the blob's
/// `signed_message`, a tombstone, …).
const OP_DOMAIN: &[u8] = b"fadogen:control-op:v1";

/// Canonical kind tags, the first byte of an op's preimage after the domain tag.
/// Stable on the wire/hash; never reorder or reuse a value.
const TAG_ADD_MEMBER: u8 = 1;
const TAG_REMOVE_MEMBER: u8 = 2;
const TAG_CHANGE_ROLE: u8 = 3;
const TAG_ROTATE_DATA_KEY: u8 = 4;

/// Canonical role tags inside an op preimage.
const ROLE_ADMIN: u8 = 1;
const ROLE_MEMBER: u8 = 2;

/// Content address of a [`ControlOp`]: SHA-256 over its canonical preimage
/// (`domain ‖ kind ‖ parents ‖ author`). Children reference their parents by this
/// id, which turns the log into a hash-linked DAG. Serialized as lowercase hex.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OpHash([u8; 32]);

impl OpHash {
    /// The raw 32-byte digest.
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// Lowercase hex encoding (the wire/display form).
    pub fn to_hex(self) -> String {
        hex::encode(self.0)
    }

    /// Parses a 32-byte digest from lowercase hex.
    pub fn from_hex(s: &str) -> Result<Self> {
        let bytes =
            hex::decode(s).map_err(|e| TeamError::Crypto(format!("Invalid op hash hex: {e}")))?;
        let bytes: [u8; 32] = bytes
            .try_into()
            .map_err(|_| TeamError::Crypto("Op hash must be 32 bytes".into()))?;
        Ok(Self(bytes))
    }
}

impl std::fmt::Debug for OpHash {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Short prefix keeps DAG debug output readable.
        write!(f, "OpHash({}…)", &self.to_hex()[..12])
    }
}

impl std::fmt::Display for OpHash {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.to_hex())
    }
}

impl Serialize for OpHash {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for OpHash {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Self::from_hex(&s).map_err(D::Error::custom)
    }
}

/// The mutation an op carries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ControlOpKind {
    /// Admit a member with the given age public key, pinned signing identity, and role.
    /// As the parentless genesis op it also bootstraps the founder (self-added admin).
    #[serde(rename_all = "camelCase")]
    AddMember {
        public_key: String,
        signing_identity: String,
        role: TeamRole,
    },
    /// Remove a member by age public key. Bumps the rotation generation (data-plane).
    #[serde(rename_all = "camelCase")]
    RemoveMember { public_key: String },
    /// Change a member's role.
    #[serde(rename_all = "camelCase")]
    ChangeRole { public_key: String, role: TeamRole },
    /// Establish a new current team data key (`new_team_vk` is its Base64 Ed25519
    /// verifying key). The fold's latest applied `RotateDataKey` IS the key that signs
    /// and verifies the blob payload, the sole, author-authorized data-key authority.
    #[serde(rename_all = "camelCase")]
    RotateDataKey { new_team_vk: String },
}

/// An immutable, author-signed control-plane operation.
///
/// The only way to obtain a sound op is [`ControlOp::signed`]; the public fields
/// exist for transport/inspection, and mutating any of them invalidates the
/// signature (caught by [`ControlOp::verify`], which recomputes the content id).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlOp {
    /// The mutation.
    pub kind: ControlOpKind,
    /// Hash-link to the causal context (the heads this op extends). Empty only for
    /// the genesis op. Order-insensitive: the preimage sorts+dedups them.
    pub parents: Vec<OpHash>,
    /// Base64 Ed25519 verifying key of the author's signing identity.
    pub author: String,
    /// Base64 Ed25519 signature by the author over [`ControlOp::id`].
    pub signature: String,
}

impl ControlOp {
    /// Builds and signs an op: derives `author` from `author_sk`, computes the
    /// content id over the canonical preimage, and signs that id.
    pub fn signed(
        kind: ControlOpKind,
        parents: Vec<OpHash>,
        author_sk: &ed25519_dalek::SigningKey,
    ) -> Self {
        let parents = canonical_parents(&parents);
        let author = crypto::verifying_key_to_base64(&author_sk.verifying_key());
        let id = OpHash(crypto::sha256(&op_preimage(&kind, &parents, &author)));
        let signature = crypto::sign(id.as_bytes(), author_sk);
        Self {
            kind,
            parents,
            author,
            signature: BASE64.encode(signature),
        }
    }

    /// The content address of this op (SHA-256 of its canonical preimage).
    /// Independent of the stored order of `parents`, the preimage sorts them.
    pub fn id(&self) -> OpHash {
        OpHash(crypto::sha256(&op_preimage(
            &self.kind,
            &self.parents,
            &self.author,
        )))
    }

    /// The author's verifying key, if `author` is well-formed.
    pub fn author_key(&self) -> Result<ed25519_dalek::VerifyingKey> {
        crypto::verifying_key_from_base64(&self.author)
    }

    /// A copy whose `parents` are in canonical form (sorted + deduped), the SAME
    /// normalization the id/signature already apply, so the result keeps this op's
    /// id and still verifies, but its `parents` bytes are canonical. The log merge
    /// ([`super::fold::union`]) uses this so two ops that differ only in parent
    /// order/duplicates collapse to byte-identical entries across peers.
    pub fn canonicalized(&self) -> Self {
        Self {
            kind: self.kind.clone(),
            parents: canonical_parents(&self.parents),
            author: self.author.clone(),
            signature: self.signature.clone(),
        }
    }

    /// Verifies the op is internally sound: the signature matches the recomputed
    /// content id under the author's key. Any tamper (kind, parents, author, or
    /// signature) flips this to `false`. Authorization (is the author an admin?)
    /// is a separate, context-dependent question handled by [`super::fold`].
    pub fn verify(&self) -> bool {
        let Ok(vk) = self.author_key() else {
            return false;
        };
        let Ok(sig_bytes) = BASE64.decode(&self.signature) else {
            return false;
        };
        let Ok(sig_array): std::result::Result<[u8; 64], _> = sig_bytes.try_into() else {
            return false;
        };
        crypto::verify_signature(self.id().as_bytes(), &sig_array, &vk)
    }
}

/// The canonical form of a parent set: sorted + deduped. The single normalization
/// used by the id/signature preimage, [`ControlOp::signed`], and
/// [`ControlOp::canonicalized`], so an op's id is independent of how its parents
/// were ordered and the merged log is byte-stable.
fn canonical_parents(parents: &[OpHash]) -> Vec<OpHash> {
    let mut canon = parents.to_vec();
    canon.sort_unstable();
    canon.dedup();
    canon
}

/// Builds the canonical, length-prefixed binary preimage that is hashed into the
/// op id (and thereby signed). Binary + length prefixes + a domain tag avoid the
/// non-canonical-JSON hazard of the now-removed `H(key_chain)`; `parents` are sorted +
/// deduped ([`canonical_parents`]) so the id is independent of their stored order.
fn op_preimage(kind: &ControlOpKind, parents: &[OpHash], author: &str) -> Vec<u8> {
    let sorted = canonical_parents(parents);

    let mut buf = Vec::new();
    buf.extend_from_slice(OP_DOMAIN);

    match kind {
        ControlOpKind::AddMember {
            public_key,
            signing_identity,
            role,
        } => {
            buf.push(TAG_ADD_MEMBER);
            push_field(&mut buf, public_key.as_bytes());
            push_field(&mut buf, signing_identity.as_bytes());
            buf.push(role_tag(*role));
        }
        ControlOpKind::RemoveMember { public_key } => {
            buf.push(TAG_REMOVE_MEMBER);
            push_field(&mut buf, public_key.as_bytes());
        }
        ControlOpKind::ChangeRole { public_key, role } => {
            buf.push(TAG_CHANGE_ROLE);
            push_field(&mut buf, public_key.as_bytes());
            buf.push(role_tag(*role));
        }
        ControlOpKind::RotateDataKey { new_team_vk } => {
            buf.push(TAG_ROTATE_DATA_KEY);
            push_field(&mut buf, new_team_vk.as_bytes());
        }
    }

    buf.extend_from_slice(&(sorted.len() as u32).to_be_bytes());
    for h in sorted {
        buf.extend_from_slice(h.as_bytes());
    }
    push_field(&mut buf, author.as_bytes());
    buf
}

/// Appends a `u32` big-endian length prefix followed by the bytes, so adjacent
/// variable-length fields can never be confused for one another.
fn push_field(buf: &mut Vec<u8>, data: &[u8]) {
    buf.extend_from_slice(&(data.len() as u32).to_be_bytes());
    buf.extend_from_slice(data);
}

fn role_tag(role: TeamRole) -> u8 {
    match role {
        TeamRole::Admin => ROLE_ADMIN,
        TeamRole::Member => ROLE_MEMBER,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A deterministic signing identity from a seed byte, stands in for the
    /// per-member key P0 derives from the age key. Returns (secret, base64 vk).
    fn identity(seed: u8) -> (ed25519_dalek::SigningKey, String) {
        let (sk, vk) = crypto::signing_keypair_from_seed(&[seed; 32]);
        (sk, crypto::verifying_key_to_base64(&vk))
    }

    fn add_member(pk: &str, id: &str, role: TeamRole) -> ControlOpKind {
        ControlOpKind::AddMember {
            public_key: pk.to_string(),
            signing_identity: id.to_string(),
            role,
        }
    }

    /// A signed op carries its author's verifying key and verifies against it; the
    /// content id is stable across calls.
    #[test]
    fn signed_op_verifies_and_has_stable_id() {
        let (sk, vk_b64) = identity(1);
        let op = ControlOp::signed(add_member("age-f", &vk_b64, TeamRole::Admin), vec![], &sk);

        assert_eq!(op.author, vk_b64, "author is the signer's verifying key");
        assert!(op.verify(), "a freshly signed op verifies");
        // Independent v1 vector from OpenSSL Ed25519 and SHA-256 over the binary fields.
        assert_eq!(
            op.id().to_hex(),
            "aa1ecff85e5945a9b3b551bd4d7707a2760843ee1adc18891befa5ff1e3cf52c"
        );
    }

    /// The content id ignores the stored order of `parents` (the preimage sorts
    /// them), so two ops that differ only in parent ordering are the same node.
    #[test]
    fn id_is_independent_of_parent_order() {
        let (sk, vk_b64) = identity(1);
        let p1 = OpHash([1u8; 32]);
        let p2 = OpHash([2u8; 32]);

        let a = ControlOp::signed(
            add_member("age-m", &vk_b64, TeamRole::Member),
            vec![p1, p2],
            &sk,
        );
        let b = ControlOp::signed(
            add_member("age-m", &vk_b64, TeamRole::Member),
            vec![p2, p1],
            &sk,
        );
        assert_eq!(a.id(), b.id(), "parent order must not change the id");
    }

    /// Distinct content yields distinct ids (kind, parents and author all bind).
    #[test]
    fn distinct_content_yields_distinct_ids() {
        let (sk, vk_b64) = identity(1);
        let base = ControlOp::signed(add_member("age-m", &vk_b64, TeamRole::Member), vec![], &sk);

        let diff_role =
            ControlOp::signed(add_member("age-m", &vk_b64, TeamRole::Admin), vec![], &sk);
        assert_ne!(base.id(), diff_role.id(), "role binds the id");

        let diff_parent = ControlOp::signed(
            add_member("age-m", &vk_b64, TeamRole::Member),
            vec![OpHash([9u8; 32])],
            &sk,
        );
        assert_ne!(base.id(), diff_parent.id(), "parents bind the id");

        let (sk2, vk2_b64) = identity(2);
        let diff_author =
            ControlOp::signed(add_member("age-m", &vk_b64, TeamRole::Member), vec![], &sk2);
        assert_ne!(base.id(), diff_author.id(), "author binds the id");
        assert_eq!(diff_author.author, vk2_b64);
    }

    /// Tampering with any signed field breaks verification: the recomputed id no
    /// longer matches the signature, and a non-author cannot re-sign.
    #[test]
    fn tampering_breaks_verification() {
        let (sk, vk_b64) = identity(1);
        let op = ControlOp::signed(add_member("age-m", &vk_b64, TeamRole::Member), vec![], &sk);
        assert!(op.verify());

        // Mutate the kind: id changes, the old signature no longer matches.
        let mut t = op.clone();
        t.kind = add_member("age-m", &vk_b64, TeamRole::Admin);
        assert!(!t.verify(), "a role swap must break the signature");

        // Add a fake parent.
        let mut t = op.clone();
        t.parents.push(OpHash([7u8; 32]));
        assert!(!t.verify(), "an injected parent must break the signature");

        // Swap the author to someone else's key (without their secret).
        let (_, other) = identity(2);
        let mut t = op.clone();
        t.author = other;
        assert!(!t.verify(), "an author swap must break the signature");

        // Garbage signature.
        let mut t = op.clone();
        t.signature = BASE64.encode([0u8; 64]);
        assert!(!t.verify(), "a forged signature must not verify");
    }

    /// A malformed author / signature is rejected rather than panicking.
    #[test]
    fn malformed_author_or_signature_is_rejected() {
        let (sk, vk_b64) = identity(1);
        let mut op = ControlOp::signed(add_member("age-m", &vk_b64, TeamRole::Member), vec![], &sk);
        op.author = "not-base64-key".to_string();
        assert!(!op.verify());

        let mut op = ControlOp::signed(add_member("age-m", &vk_b64, TeamRole::Member), vec![], &sk);
        op.signature = "@@not-base64@@".to_string();
        assert!(!op.verify());
    }

    /// An op survives a JSON round-trip with id + signature intact (forward-ready
    /// for the P2 in-blob control log).
    #[test]
    fn json_round_trip_preserves_id_and_signature() {
        let (sk, vk_b64) = identity(1);
        let parent = OpHash([3u8; 32]);
        let op = ControlOp::signed(
            ControlOpKind::RotateDataKey {
                new_team_vk: "NEWVK".to_string(),
            },
            vec![parent],
            &sk,
        );

        let json = serde_json::to_string(&op).unwrap();
        let back: ControlOp = serde_json::from_str(&json).unwrap();
        assert_eq!(back.id(), op.id());
        assert_eq!(back, op);
        assert!(back.verify());
        assert_eq!(back.author, vk_b64);
    }

    /// `OpHash` serializes as lowercase hex and round-trips.
    #[test]
    fn op_hash_hex_round_trip() {
        let h = OpHash([0xABu8; 32]);
        assert_eq!(h.to_hex(), "ab".repeat(32));
        assert_eq!(OpHash::from_hex(&h.to_hex()).unwrap(), h);
        assert!(OpHash::from_hex("zz").is_err());

        let json = serde_json::to_string(&h).unwrap();
        assert_eq!(json, format!("\"{}\"", "ab".repeat(32)));
        let back: OpHash = serde_json::from_str(&json).unwrap();
        assert_eq!(back, h);
    }
}
