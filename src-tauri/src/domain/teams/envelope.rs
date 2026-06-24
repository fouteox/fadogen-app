//! Double-envelope team blob format with Ed25519 signatures.
//!
//! Outer envelope: AGE-encrypted for all members.
//! Inner envelope: AGE-encrypted team signing key for admins only.

use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use serde::{Deserialize, Serialize};

use super::crypto;
use super::error::{Result, TeamError};
#[cfg(test)]
use super::model::ServerStatus;
use super::model::{Integration, Server, TeamMember, TeamRole};

// =============================================================================
// FILE STRUCTURES
// =============================================================================

/// Entry in the key rotation chain.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyChainEntry {
    /// Ed25519 verifying key (Base64-encoded 32 bytes).
    pub verifying_key: String,
    /// None for the root entry. For rotation entries: Ed25519 signature of this
    /// entry's verifying_key bytes, made by the PREVIOUS entry's signing key.
    pub signature: Option<String>,
}

impl KeyChainEntry {
    /// Creates a single-entry key chain for the original (root) verifying key.
    pub fn root(verifying_key: String) -> Vec<Self> {
        vec![Self {
            verifying_key,
            signature: None,
        }]
    }

    /// Creates a rotation entry: signs the new verifying key with the old signing key.
    pub fn rotation(
        new_verifying_key: &ed25519_dalek::VerifyingKey,
        old_signing_key: &ed25519_dalek::SigningKey,
    ) -> Self {
        let new_vk_b64 = crypto::verifying_key_to_base64(new_verifying_key);
        let sig = crypto::sign(&new_verifying_key.to_bytes(), old_signing_key);
        Self {
            verifying_key: new_vk_b64,
            signature: Some(BASE64.encode(sig)),
        }
    }
}

/// The inner structure (serialized before outer AGE encryption).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamBlobInner {
    /// Ed25519 signature over (version || payload_bytes), Base64-encoded.
    pub signature: String,
    /// Monotonic version counter (starts at 1).
    pub version: u64,
    /// Team verifying key (Base64-encoded 32 bytes).
    pub team_verifying_key: String,
    /// Key rotation chain.
    pub key_chain: Vec<KeyChainEntry>,
    /// Base64-encoded raw payload JSON bytes (signed verbatim, never re-derived).
    pub raw_payload: String,
    /// AGE-encrypted team signing key for admins only (Base64-encoded).
    pub admin_envelope: String,
}

/// The outer file format (team.spin).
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
    pub members: Vec<TeamMember>,
}

/// Complete decrypted result.
#[derive(Debug, Clone)]
pub struct DecryptedTeam {
    pub payload: TeamPayload,
    pub is_admin: bool,
    pub version: u64,
    pub team_verifying_key: String,
    pub team_signing_key: Option<String>,
    pub key_chain: Vec<KeyChainEntry>,
}

impl DecryptedTeam {
    /// Returns the signing key or an error if the user is not an admin.
    pub fn require_signing_key(&self) -> Result<&str> {
        self.team_signing_key
            .as_deref()
            .ok_or_else(|| TeamError::NotAdmin("Admin signing key not available".to_string()))
    }
}

// =============================================================================
// CREATION
// =============================================================================

/// Creates a complete team blob file (outer AGE envelope).
pub fn create_team_blob(
    members: &[TeamMember],
    payload: &TeamPayload,
    signing_key: &ed25519_dalek::SigningKey,
    verifying_key: &ed25519_dalek::VerifyingKey,
    key_chain: &[KeyChainEntry],
    version: u64,
) -> Result<String> {
    let payload_bytes = serde_json::to_vec(payload)
        .map_err(|e| TeamError::Crypto(format!("Failed to serialize payload: {e}")))?;

    // Sign: version (8 bytes BE) || payload_bytes
    let signed_data = [&version.to_be_bytes()[..], &payload_bytes].concat();
    let signature = crypto::sign(&signed_data, signing_key);

    let admin_pubkeys: Vec<&str> = members
        .iter()
        .filter(|m| m.role == TeamRole::Admin)
        .map(|m| m.public_key.as_str())
        .collect();

    if admin_pubkeys.is_empty() {
        return Err(TeamError::Crypto("At least one admin is required".into()));
    }

    let admin_envelope_bytes =
        crypto::encrypt_for_recipients(&signing_key.to_bytes(), &admin_pubkeys)?;

    let inner = TeamBlobInner {
        signature: BASE64.encode(signature),
        version,
        team_verifying_key: crypto::verifying_key_to_base64(verifying_key),
        key_chain: key_chain.to_vec(),
        raw_payload: BASE64.encode(&payload_bytes),
        admin_envelope: BASE64.encode(&admin_envelope_bytes),
    };

    let inner_bytes = serde_json::to_vec(&inner)
        .map_err(|e| TeamError::Crypto(format!("Failed to serialize inner: {e}")))?;

    let all_pubkeys: Vec<&str> = members.iter().map(|m| m.public_key.as_str()).collect();
    let outer_encrypted = crypto::encrypt_for_recipients(&inner_bytes, &all_pubkeys)?;
    let padded = crypto::pad_to_step(&outer_encrypted, 4096);

    let blob_file = TeamBlobFile {
        data: BASE64.encode(&padded),
    };

    serde_json::to_string_pretty(&blob_file)
        .map_err(|e| TeamError::Crypto(format!("Failed to serialize blob file: {e}")))
}

/// Builds a one-shot "tombstone" blob addressed to a removed member.
///
/// Unlike [`create_team_blob`], the outer AGE envelope is encrypted ONLY for the
/// removed member (not the whole member list), and the payload carries no team
/// secrets — just the post-removal member list, which no longer contains the
/// removed member. Signed by the team key + key chain, it lets the removed
/// member authenticate their own eviction (decrypt + verify, then observe their
/// absence from the verified members) without gaining access to data they may no
/// longer see.
pub fn create_tombstone_blob(
    removed_member_pubkey: &str,
    members: &[TeamMember],
    team_name: &str,
    signing_key: &ed25519_dalek::SigningKey,
    verifying_key: &ed25519_dalek::VerifyingKey,
    key_chain: &[KeyChainEntry],
    version: u64,
) -> Result<String> {
    let payload = TeamPayload {
        name: team_name.to_string(),
        description: None,
        topic_id: None,
        integrations: Vec::new(),
        servers: Vec::new(),
        members: members.to_vec(),
    };

    let payload_bytes = serde_json::to_vec(&payload)
        .map_err(|e| TeamError::Crypto(format!("Failed to serialize tombstone payload: {e}")))?;

    // Sign: version (8 bytes BE) || payload_bytes, identical to create_team_blob.
    let signed_data = [&version.to_be_bytes()[..], &payload_bytes].concat();
    let signature = crypto::sign(&signed_data, signing_key);

    let inner = TeamBlobInner {
        signature: BASE64.encode(signature),
        version,
        team_verifying_key: crypto::verifying_key_to_base64(verifying_key),
        key_chain: key_chain.to_vec(),
        raw_payload: BASE64.encode(&payload_bytes),
        // The removed member is not an admin: there is no signing key to share.
        admin_envelope: String::new(),
    };

    let inner_bytes = serde_json::to_vec(&inner)
        .map_err(|e| TeamError::Crypto(format!("Failed to serialize tombstone inner: {e}")))?;

    // Outer envelope addressed ONLY to the removed member.
    let outer_encrypted = crypto::encrypt_for_recipients(&inner_bytes, &[removed_member_pubkey])?;
    let padded = crypto::pad_to_step(&outer_encrypted, 4096);

    let blob_file = TeamBlobFile {
        data: BASE64.encode(&padded),
    };

    serde_json::to_string_pretty(&blob_file)
        .map_err(|e| TeamError::Crypto(format!("Failed to serialize tombstone blob: {e}")))
}

// =============================================================================
// DECRYPTION
// =============================================================================

/// Decrypts a team blob using the user's AGE secret key.
/// Optionally validates the key chain against a trusted verifying key.
pub fn decrypt_team_blob(
    content: &str,
    secret_key: &str,
    trusted_verifying_key: Option<&str>,
) -> Result<DecryptedTeam> {
    let blob_file: TeamBlobFile = serde_json::from_str(content)
        .map_err(|e| TeamError::Crypto(format!("Failed to parse team.spin: {e}")))?;

    let padded = BASE64
        .decode(&blob_file.data)
        .map_err(|e| TeamError::Crypto(format!("Base64 decode error: {e}")))?;

    let outer_encrypted = crypto::unpad_from_step(&padded)?;
    let inner_bytes = crypto::decrypt(&outer_encrypted, secret_key)?;

    let inner: TeamBlobInner = serde_json::from_slice(&inner_bytes)
        .map_err(|e| TeamError::Crypto(format!("Failed to parse inner: {e}")))?;

    if let Some(trusted_key_b64) = trusted_verifying_key
        && !verify_key_chain(&inner.key_chain, trusted_key_b64, &inner.team_verifying_key)
    {
        return Err(TeamError::SignatureInvalid(
            "Key chain verification failed".into(),
        ));
    }

    let payload_bytes = BASE64
        .decode(&inner.raw_payload)
        .map_err(|e| TeamError::Crypto(format!("Invalid raw_payload base64: {e}")))?;

    let verifying_key = crypto::verifying_key_from_base64(&inner.team_verifying_key)?;
    let signed_data = [&inner.version.to_be_bytes()[..], &payload_bytes].concat();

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

    let payload: TeamPayload = serde_json::from_slice(&payload_bytes)
        .map_err(|e| TeamError::Crypto(format!("Failed to parse payload: {e}")))?;

    let admin_envelope_bytes = BASE64
        .decode(&inner.admin_envelope)
        .map_err(|e| TeamError::Crypto(format!("Invalid admin envelope base64: {e}")))?;

    let (is_admin, team_signing_key) = match crypto::decrypt(&admin_envelope_bytes, secret_key) {
        Ok(sk_bytes) => (true, Some(BASE64.encode(&sk_bytes))),
        Err(_) => (false, None),
    };

    Ok(DecryptedTeam {
        payload,
        is_admin,
        version: inner.version,
        team_verifying_key: inner.team_verifying_key,
        team_signing_key,
        key_chain: inner.key_chain,
    })
}

// =============================================================================
// THREE-WAY MERGE
// =============================================================================

/// Merges two diverged payloads using a common ancestor (base).
///
/// For collections (integrations, servers, members): items added by either side
/// are included, items deleted by either side are excluded, and conflicts
/// (both sides changed the same item) are resolved in favor of local.
///
/// For scalar fields (name, description, topic_id): if only one side changed
/// a value, that change wins; if both changed, local wins.
pub fn three_way_merge(
    base: &TeamPayload,
    local: &TeamPayload,
    remote: &TeamPayload,
) -> TeamPayload {
    TeamPayload {
        name: three_way_scalar(&base.name, &local.name, &remote.name),
        description: three_way_scalar(&base.description, &local.description, &remote.description),
        topic_id: three_way_scalar(&base.topic_id, &local.topic_id, &remote.topic_id),
        integrations: three_way_merge_items(
            &base.integrations,
            &local.integrations,
            &remote.integrations,
            |i| &i.id,
        ),
        servers: three_way_merge_items(&base.servers, &local.servers, &remote.servers, |s| &s.id),
        members: three_way_merge_items(&base.members, &local.members, &remote.members, |m| {
            &m.public_key
        }),
    }
}

/// Order-independent semantic equality for two payloads.
pub fn payloads_equal(a: &TeamPayload, b: &TeamPayload) -> bool {
    a.name == b.name
        && a.description == b.description
        && a.topic_id == b.topic_id
        && sets_equal(&a.integrations, &b.integrations, |i| &i.id)
        && sets_equal(&a.servers, &b.servers, |s| &s.id)
        && sets_equal(&a.members, &b.members, |m| &m.public_key)
}

fn sets_equal<T: PartialEq, K: Eq + std::hash::Hash>(
    a: &[T],
    b: &[T],
    key_fn: impl Fn(&T) -> &K,
) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let b_map: std::collections::HashMap<&K, &T> = b.iter().map(|i| (key_fn(i), i)).collect();
    a.iter()
        .all(|item| b_map.get(key_fn(item)).is_some_and(|bi| item == *bi))
}

fn three_way_scalar<T: Clone + PartialEq>(base: &T, local: &T, remote: &T) -> T {
    if remote != base && local == base {
        remote.clone()
    } else {
        local.clone()
    }
}

fn three_way_merge_items<T: Clone + PartialEq, K: Eq + std::hash::Hash>(
    base: &[T],
    local: &[T],
    remote: &[T],
    key_fn: impl Fn(&T) -> &K,
) -> Vec<T> {
    use std::collections::{HashMap, HashSet};

    let base_map: HashMap<&K, &T> = base.iter().map(|i| (key_fn(i), i)).collect();
    let remote_map: HashMap<&K, &T> = remote.iter().map(|i| (key_fn(i), i)).collect();

    let mut result = Vec::new();
    let mut seen = HashSet::new();

    // Walk local items
    for item in local {
        let k = key_fn(item);
        seen.insert(k);
        if let Some(remote_item) = remote_map.get(k) {
            // Present in both local and remote
            if let Some(base_item) = base_map.get(k) {
                // Present in base: check who changed it
                let local_changed = item != *base_item;
                let remote_changed = *remote_item != *base_item;
                if remote_changed && !local_changed {
                    result.push((*remote_item).clone());
                } else {
                    result.push(item.clone());
                }
            } else {
                // Both added (UUID collision) → local wins
                result.push(item.clone());
            }
        } else if !base_map.contains_key(k) {
            // Local added (not in base, not in remote)
            result.push(item.clone());
        }
        // else: in base + local but not remote → remote deleted → exclude
    }

    // Walk remote items not yet seen
    for item in remote {
        let k = key_fn(item);
        if seen.contains(k) {
            continue;
        }
        if !base_map.contains_key(k) {
            // Remote added (not in base, not in local)
            result.push(item.clone());
        }
        // else: in base + remote but not local → local deleted → exclude
    }

    result
}

// =============================================================================
// KEY CHAIN VERIFICATION
// =============================================================================

/// Verifies the key chain from a trusted key to the current key using Ed25519.
///
/// The `trusted_key` can appear at any position in the chain. From that position
/// onward, each entry's signature is verified against the previous entry's
/// verifying key. The last entry must match `current_key`.
pub fn verify_key_chain(key_chain: &[KeyChainEntry], trusted_key: &str, current_key: &str) -> bool {
    if key_chain.is_empty() || key_chain[0].signature.is_some() {
        return false;
    }

    let Some(start) = key_chain
        .iter()
        .position(|e| e.verifying_key == trusted_key)
    else {
        return false;
    };

    for window in key_chain[start..].windows(2) {
        let (prev, next) = (&window[0], &window[1]);

        let Some(sig_b64) = &next.signature else {
            return false;
        };

        let Ok(sig_bytes) = BASE64.decode(sig_b64) else {
            return false;
        };
        let Ok(sig_array): std::result::Result<[u8; 64], _> = sig_bytes.try_into() else {
            return false;
        };

        let Ok(new_vk_bytes) = BASE64.decode(&next.verifying_key) else {
            return false;
        };
        let Ok(new_vk_32): std::result::Result<[u8; 32], _> = new_vk_bytes.try_into() else {
            return false;
        };

        let Ok(prev_vk) = crypto::verifying_key_from_base64(&prev.verifying_key) else {
            return false;
        };

        if !crypto::verify_signature(&new_vk_32, &sig_array, &prev_vk) {
            return false;
        }
    }

    key_chain
        .last()
        .is_some_and(|last| last.verifying_key == current_key)
}

#[cfg(test)]
mod tests {
    use super::*;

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
            },
            TeamMember {
                public_key: member_pubkey.to_string(),
                name: "Regular Member".to_string(),
                role: TeamRole::Member,
                added_at: "2025-01-01T00:00:00Z".to_string(),
            },
        ];

        let payload = TeamPayload {
            name: "Test Team".to_string(),
            description: Some("A test team".to_string()),
            topic_id: None,
            integrations: vec![],
            servers: vec![],
            members: members.clone(),
        };

        (payload, members)
    }

    fn make_member(pubkey: &str, name: &str, role: TeamRole) -> TeamMember {
        TeamMember {
            public_key: pubkey.to_string(),
            name: name.to_string(),
            role,
            added_at: "2025-01-01T00:00:00Z".to_string(),
        }
    }

    #[test]
    fn test_create_and_decrypt_team_blob() {
        let admin_secret = crypto::test_helpers::generate_secret_key();
        let admin_pubkey = crypto::test_helpers::get_public_key(&admin_secret);

        let member_secret = crypto::test_helpers::generate_secret_key();
        let member_pubkey = crypto::test_helpers::get_public_key(&member_secret);

        let (signing_key, verifying_key) = crypto::generate_signing_keypair().unwrap();

        let (payload, members) = make_test_payload(&admin_pubkey, &member_pubkey);

        let key_chain = KeyChainEntry::root(crypto::verifying_key_to_base64(&verifying_key));

        let blob = create_team_blob(
            &members,
            &payload,
            &signing_key,
            &verifying_key,
            &key_chain,
            1,
        )
        .unwrap();

        // Admin can decrypt and gets signing key
        let admin_result = decrypt_team_blob(&blob, &admin_secret, None).unwrap();
        assert_eq!(admin_result.payload.name, "Test Team");
        assert!(admin_result.is_admin);
        assert!(admin_result.team_signing_key.is_some());
        assert_eq!(admin_result.version, 1);
        assert_eq!(admin_result.key_chain.len(), 1);

        // Member can decrypt but doesn't get signing key
        let member_result = decrypt_team_blob(&blob, &member_secret, None).unwrap();
        assert_eq!(member_result.payload.name, "Test Team");
        assert!(!member_result.is_admin);
        assert!(member_result.team_signing_key.is_none());
        assert_eq!(member_result.version, 1);

        // Random key cannot decrypt
        let random_secret = crypto::test_helpers::generate_secret_key();
        assert!(decrypt_team_blob(&blob, &random_secret, None).is_err());
    }

    #[test]
    fn test_signature_verification_with_trusted_key() {
        let admin_secret = crypto::test_helpers::generate_secret_key();
        let admin_pubkey = crypto::test_helpers::get_public_key(&admin_secret);

        let (signing_key, verifying_key) = crypto::generate_signing_keypair().unwrap();
        let vk_b64 = crypto::verifying_key_to_base64(&verifying_key);

        let members = vec![make_member(&admin_pubkey, "Admin", TeamRole::Admin)];

        let payload = TeamPayload {
            name: "Signed Team".to_string(),
            description: None,
            topic_id: None,
            integrations: vec![],
            servers: vec![],
            members: members.clone(),
        };

        let key_chain = KeyChainEntry::root(vk_b64.clone());

        let blob = create_team_blob(
            &members,
            &payload,
            &signing_key,
            &verifying_key,
            &key_chain,
            1,
        )
        .unwrap();

        // Trusted key matches → succeeds
        let result = decrypt_team_blob(&blob, &admin_secret, Some(&vk_b64));
        assert!(result.is_ok());

        // Wrong trusted key → fails key chain verification
        let (_, other_vk) = crypto::generate_signing_keypair().unwrap();
        let other_vk_b64 = crypto::verifying_key_to_base64(&other_vk);
        let result = decrypt_team_blob(&blob, &admin_secret, Some(&other_vk_b64));
        assert!(result.is_err());
    }

    // =========================================================================
    // KEY CHAIN ROTATION TESTS
    // =========================================================================

    #[test]
    fn test_key_chain_entry_rotation() {
        let (old_sk, old_vk) = crypto::generate_signing_keypair().unwrap();
        let (_, new_vk) = crypto::generate_signing_keypair().unwrap();

        let entry = KeyChainEntry::rotation(&new_vk, &old_sk);
        assert_eq!(
            entry.verifying_key,
            crypto::verifying_key_to_base64(&new_vk)
        );
        assert!(entry.signature.is_some());

        // Signature should be verifiable with the old verifying key
        let sig_bytes = BASE64.decode(entry.signature.as_ref().unwrap()).unwrap();
        let sig_array: [u8; 64] = sig_bytes.try_into().unwrap();
        assert!(crypto::verify_signature(
            &new_vk.to_bytes(),
            &sig_array,
            &old_vk
        ));
    }

    #[test]
    fn test_verify_key_chain_single_rotation() {
        let (sk_a, vk_a) = crypto::generate_signing_keypair().unwrap();
        let (_, vk_b) = crypto::generate_signing_keypair().unwrap();
        let vk_a_b64 = crypto::verifying_key_to_base64(&vk_a);
        let vk_b_b64 = crypto::verifying_key_to_base64(&vk_b);

        let chain = vec![
            KeyChainEntry {
                verifying_key: vk_a_b64.clone(),
                signature: None,
            },
            KeyChainEntry::rotation(&vk_b, &sk_a),
        ];

        assert!(verify_key_chain(&chain, &vk_a_b64, &vk_b_b64));
    }

    #[test]
    fn test_verify_key_chain_multi_rotation() {
        let (sk_a, vk_a) = crypto::generate_signing_keypair().unwrap();
        let (sk_b, vk_b) = crypto::generate_signing_keypair().unwrap();
        let (sk_c, vk_c) = crypto::generate_signing_keypair().unwrap();
        let (_, vk_d) = crypto::generate_signing_keypair().unwrap();

        let vk_a_b64 = crypto::verifying_key_to_base64(&vk_a);
        let vk_b_b64 = crypto::verifying_key_to_base64(&vk_b);
        let vk_d_b64 = crypto::verifying_key_to_base64(&vk_d);

        let chain = vec![
            KeyChainEntry {
                verifying_key: vk_a_b64.clone(),
                signature: None,
            },
            KeyChainEntry::rotation(&vk_b, &sk_a),
            KeyChainEntry::rotation(&vk_c, &sk_b),
            KeyChainEntry::rotation(&vk_d, &sk_c),
        ];

        // Trusted = A (root), current = D
        assert!(verify_key_chain(&chain, &vk_a_b64, &vk_d_b64));

        // Trusted = B (intermediate), current = D
        assert!(verify_key_chain(&chain, &vk_b_b64, &vk_d_b64));
    }

    #[test]
    fn test_verify_key_chain_trusted_key_not_in_chain() {
        let (sk_a, vk_a) = crypto::generate_signing_keypair().unwrap();
        let (_, vk_b) = crypto::generate_signing_keypair().unwrap();
        let (_, vk_x) = crypto::generate_signing_keypair().unwrap();

        let vk_a_b64 = crypto::verifying_key_to_base64(&vk_a);
        let vk_b_b64 = crypto::verifying_key_to_base64(&vk_b);
        let vk_x_b64 = crypto::verifying_key_to_base64(&vk_x);

        let chain = vec![
            KeyChainEntry {
                verifying_key: vk_a_b64,
                signature: None,
            },
            KeyChainEntry::rotation(&vk_b, &sk_a),
        ];

        // Unknown trusted key → rejected
        assert!(!verify_key_chain(&chain, &vk_x_b64, &vk_b_b64));
    }

    #[test]
    fn test_verify_key_chain_invalid_signature() {
        let (_, vk_a) = crypto::generate_signing_keypair().unwrap();
        let (_, vk_b) = crypto::generate_signing_keypair().unwrap();
        // Sign with a WRONG key (not sk_a)
        let (wrong_sk, _) = crypto::generate_signing_keypair().unwrap();

        let vk_a_b64 = crypto::verifying_key_to_base64(&vk_a);
        let vk_b_b64 = crypto::verifying_key_to_base64(&vk_b);

        let chain = vec![
            KeyChainEntry {
                verifying_key: vk_a_b64.clone(),
                signature: None,
            },
            KeyChainEntry::rotation(&vk_b, &wrong_sk), // forged!
        ];

        assert!(!verify_key_chain(&chain, &vk_a_b64, &vk_b_b64));
    }

    #[test]
    fn test_verify_key_chain_member_forge_attempt() {
        // A member (non-admin) tries to forge a rotation entry
        let (sk_a, vk_a) = crypto::generate_signing_keypair().unwrap();
        let (_, vk_b) = crypto::generate_signing_keypair().unwrap();
        // Member generates their own keypair and tries to rotate
        let (member_sk, member_vk) = crypto::generate_signing_keypair().unwrap();

        let vk_a_b64 = crypto::verifying_key_to_base64(&vk_a);
        let vk_b_b64 = crypto::verifying_key_to_base64(&vk_b);

        let chain = vec![
            KeyChainEntry {
                verifying_key: vk_a_b64.clone(),
                signature: None,
            },
            KeyChainEntry::rotation(&vk_b, &sk_a), // legitimate
            // Member forges this entry (signs with their own key, not sk_b)
            KeyChainEntry::rotation(&member_vk, &member_sk),
        ];

        let member_vk_b64 = crypto::verifying_key_to_base64(&member_vk);
        assert!(!verify_key_chain(&chain, &vk_a_b64, &member_vk_b64));
        // Also from B's perspective
        assert!(!verify_key_chain(&chain, &vk_b_b64, &member_vk_b64));
    }

    #[test]
    fn test_verify_key_chain_empty_chain() {
        let (_, vk) = crypto::generate_signing_keypair().unwrap();
        let vk_b64 = crypto::verifying_key_to_base64(&vk);
        assert!(!verify_key_chain(&[], &vk_b64, &vk_b64));
    }

    #[test]
    fn test_verify_key_chain_root_with_signature() {
        // Root entry should NOT have a signature
        let (sk_a, vk_a) = crypto::generate_signing_keypair().unwrap();
        let vk_a_b64 = crypto::verifying_key_to_base64(&vk_a);
        let bogus_sig = BASE64.encode(crypto::sign(&vk_a.to_bytes(), &sk_a));

        let chain = vec![KeyChainEntry {
            verifying_key: vk_a_b64.clone(),
            signature: Some(bogus_sig),
        }];

        assert!(!verify_key_chain(&chain, &vk_a_b64, &vk_a_b64));
    }

    #[test]
    fn test_create_decrypt_blob_with_rotation() {
        // Setup: 2 admins (A1, A2) + 1 member (M), signing key K1
        let a1_secret = crypto::test_helpers::generate_secret_key();
        let a2_secret = crypto::test_helpers::generate_secret_key();
        let a2_pubkey = crypto::test_helpers::get_public_key(&a2_secret);
        let m_secret = crypto::test_helpers::generate_secret_key();
        let m_pubkey = crypto::test_helpers::get_public_key(&m_secret);

        let (sk1, vk1) = crypto::generate_signing_keypair().unwrap();
        let vk1_b64 = crypto::verifying_key_to_base64(&vk1);

        let chain_v1 = KeyChainEntry::root(vk1_b64.clone());

        // Simulate rotation: remove A1, generate K2
        let (sk2, vk2) = crypto::generate_signing_keypair().unwrap();
        let vk2_b64 = crypto::verifying_key_to_base64(&vk2);

        let rotation_entry = KeyChainEntry::rotation(&vk2, &sk1);
        let chain_v2 = vec![chain_v1[0].clone(), rotation_entry];

        // Only A2 and M remain after rotation
        let members_v2 = vec![
            make_member(&a2_pubkey, "Admin2", TeamRole::Admin),
            make_member(&m_pubkey, "Member", TeamRole::Member),
        ];
        let payload_v2 = TeamPayload {
            name: "Team".to_string(),
            description: None,
            topic_id: None,
            integrations: vec![],
            servers: vec![],
            members: members_v2.clone(),
        };

        let blob_v2 = create_team_blob(&members_v2, &payload_v2, &sk2, &vk2, &chain_v2, 2).unwrap();

        // A2 decrypts with trusted=vk1 → key chain valid, gets new signing key
        let a2_result = decrypt_team_blob(&blob_v2, &a2_secret, Some(&vk1_b64)).unwrap();
        assert!(a2_result.is_admin);
        assert!(a2_result.team_signing_key.is_some());
        assert_eq!(a2_result.team_verifying_key, vk2_b64);
        assert_eq!(a2_result.key_chain.len(), 2);

        // M decrypts with trusted=vk1 → key chain valid
        let m_result = decrypt_team_blob(&blob_v2, &m_secret, Some(&vk1_b64)).unwrap();
        assert!(!m_result.is_admin);
        assert_eq!(m_result.team_verifying_key, vk2_b64);

        // A1 (removed) cannot decrypt the outer envelope
        assert!(decrypt_team_blob(&blob_v2, &a1_secret, None).is_err());

        // Verify with wrong trusted key still fails
        let (_, vk_random) = crypto::generate_signing_keypair().unwrap();
        let vk_random_b64 = crypto::verifying_key_to_base64(&vk_random);
        assert!(decrypt_team_blob(&blob_v2, &a2_secret, Some(&vk_random_b64)).is_err());
    }

    #[test]
    fn test_blob_after_rotation_has_correct_recipients() {
        // After rotation, the removed admin's AGE key is not in admin recipients
        let a1_secret = crypto::test_helpers::generate_secret_key();
        let a1_pubkey = crypto::test_helpers::get_public_key(&a1_secret);
        let a2_secret = crypto::test_helpers::generate_secret_key();
        let a2_pubkey = crypto::test_helpers::get_public_key(&a2_secret);

        let (sk1, vk1) = crypto::generate_signing_keypair().unwrap();
        let vk1_b64 = crypto::verifying_key_to_base64(&vk1);

        // V1: both are admins
        let members_v1 = vec![
            make_member(&a1_pubkey, "Admin1", TeamRole::Admin),
            make_member(&a2_pubkey, "Admin2", TeamRole::Admin),
        ];
        let payload_v1 = TeamPayload {
            name: "Team".to_string(),
            description: None,
            topic_id: None,
            integrations: vec![],
            servers: vec![],
            members: members_v1.clone(),
        };
        let chain_v1 = KeyChainEntry::root(vk1_b64.clone());
        let blob_v1 = create_team_blob(&members_v1, &payload_v1, &sk1, &vk1, &chain_v1, 1).unwrap();

        // Both can decrypt as admin in v1
        let a1_v1 = decrypt_team_blob(&blob_v1, &a1_secret, None).unwrap();
        assert!(a1_v1.is_admin);
        let a2_v1 = decrypt_team_blob(&blob_v1, &a2_secret, None).unwrap();
        assert!(a2_v1.is_admin);

        // V2: A1 removed, rotation
        let (sk2, vk2) = crypto::generate_signing_keypair().unwrap();
        let rotation_entry = KeyChainEntry::rotation(&vk2, &sk1);
        let chain_v2 = vec![chain_v1[0].clone(), rotation_entry];

        let members_v2 = vec![make_member(&a2_pubkey, "Admin2", TeamRole::Admin)];
        let payload_v2 = TeamPayload {
            members: members_v2.clone(),
            ..payload_v1
        };
        let blob_v2 = create_team_blob(&members_v2, &payload_v2, &sk2, &vk2, &chain_v2, 2).unwrap();

        // A2 still gets admin + signing key
        let a2_v2 = decrypt_team_blob(&blob_v2, &a2_secret, Some(&vk1_b64)).unwrap();
        assert!(a2_v2.is_admin);
        assert!(a2_v2.team_signing_key.is_some());

        // A1 cannot decrypt at all (not in outer AGE recipients)
        assert!(decrypt_team_blob(&blob_v2, &a1_secret, None).is_err());
    }

    #[test]
    fn test_verify_key_chain_no_rotation() {
        // Single-entry chain (no rotation), trusted == current
        let (_, vk) = crypto::generate_signing_keypair().unwrap();
        let vk_b64 = crypto::verifying_key_to_base64(&vk);

        let chain = KeyChainEntry::root(vk_b64.clone());
        assert!(verify_key_chain(&chain, &vk_b64, &vk_b64));

        // Different trusted key → fails
        let (_, other_vk) = crypto::generate_signing_keypair().unwrap();
        let other_b64 = crypto::verifying_key_to_base64(&other_vk);
        assert!(!verify_key_chain(&chain, &other_b64, &vk_b64));
    }

    // =========================================================================
    // THREE-WAY MERGE TESTS
    // =========================================================================

    fn make_integration(id: &str, creds: &str) -> Integration {
        use crate::domain::integrations::model::IntegrationType;
        Integration {
            id: id.to_string(),
            provider: IntegrationType::Cloudflare,
            credentials: creds.to_string(),
            created_at: "2025-01-01T00:00:00Z".to_string(),
        }
    }

    fn make_server(id: &str, name: &str) -> Server {
        use crate::domain::integrations::model::IntegrationType;
        Server {
            id: id.to_string(),
            name: name.to_string(),
            provider: Some(IntegrationType::Hetzner),
            ip: "1.2.3.4".to_string(),
            status: ServerStatus::Ready,
            provider_server_id: None,
            integration_id: None,
            provider_ssh_key_id: None,
            username: None,
            port: None,
            password: None,
            sudo_password: None,
            initial_private_key: None,
            initial_agent_public_key: None,
            managed_username: None,
            managed_private_key: None,
            managed_public_key: None,
            admin_private_key: None,
            admin_public_key: None,
            tunnel: None,
            traefik_dns_providers: Vec::new(),
            architecture: None,
            created_at: "2025-01-01T00:00:00Z".to_string(),
        }
    }

    fn make_payload(
        name: &str,
        integrations: Vec<Integration>,
        servers: Vec<Server>,
        members: Vec<TeamMember>,
    ) -> TeamPayload {
        TeamPayload {
            name: name.to_string(),
            description: None,
            topic_id: None,
            integrations,
            servers,
            members,
        }
    }

    #[test]
    fn test_merge_both_add_different_integrations() {
        let x = make_integration("x", "cx");
        let w = make_integration("w", "cw");
        let v = make_integration("v", "cv");

        let base = make_payload("t", vec![x.clone()], vec![], vec![]);
        let local = make_payload("t", vec![x.clone(), w.clone()], vec![], vec![]);
        let remote = make_payload("t", vec![x.clone(), v.clone()], vec![], vec![]);

        let merged = three_way_merge(&base, &local, &remote);
        assert_eq!(merged.integrations.len(), 3);
        assert!(merged.integrations.iter().any(|i| i.id == "x"));
        assert!(merged.integrations.iter().any(|i| i.id == "w"));
        assert!(merged.integrations.iter().any(|i| i.id == "v"));
    }

    #[test]
    fn test_merge_one_adds_other_deletes_different() {
        let x = make_integration("x", "cx");
        let y = make_integration("y", "cy");
        let w = make_integration("w", "cw");

        let base = make_payload("t", vec![x.clone(), y.clone()], vec![], vec![]);
        let local = make_payload("t", vec![x.clone(), y.clone(), w.clone()], vec![], vec![]);
        let remote = make_payload("t", vec![x.clone()], vec![], vec![]);

        let merged = three_way_merge(&base, &local, &remote);
        assert_eq!(merged.integrations.len(), 2);
        assert!(merged.integrations.iter().any(|i| i.id == "x"));
        assert!(merged.integrations.iter().any(|i| i.id == "w"));
        assert!(!merged.integrations.iter().any(|i| i.id == "y"));
    }

    #[test]
    fn test_merge_both_delete_same_item() {
        let x = make_integration("x", "cx");
        let y = make_integration("y", "cy");

        let base = make_payload("t", vec![x.clone(), y.clone()], vec![], vec![]);
        let local = make_payload("t", vec![x.clone()], vec![], vec![]);
        let remote = make_payload("t", vec![x.clone()], vec![], vec![]);

        let merged = three_way_merge(&base, &local, &remote);
        assert_eq!(merged.integrations.len(), 1);
        assert!(merged.integrations.iter().any(|i| i.id == "x"));
    }

    #[test]
    fn test_merge_one_updates_credentials_other_doesnt() {
        let x_old = make_integration("x", "cred-old");
        let x_new = make_integration("x", "cred-new");

        let base = make_payload("t", vec![x_old.clone()], vec![], vec![]);
        let local = make_payload("t", vec![x_old.clone()], vec![], vec![]);
        let remote = make_payload("t", vec![x_new.clone()], vec![], vec![]);

        let merged = three_way_merge(&base, &local, &remote);
        assert_eq!(merged.integrations.len(), 1);
        assert_eq!(merged.integrations[0].credentials, "cred-new");
    }

    #[test]
    fn test_merge_both_update_same_credentials_local_wins() {
        let x_old = make_integration("x", "old");
        let x_a = make_integration("x", "a");
        let x_b = make_integration("x", "b");

        let base = make_payload("t", vec![x_old], vec![], vec![]);
        let local = make_payload("t", vec![x_a], vec![], vec![]);
        let remote = make_payload("t", vec![x_b], vec![], vec![]);

        let merged = three_way_merge(&base, &local, &remote);
        assert_eq!(merged.integrations.len(), 1);
        assert_eq!(merged.integrations[0].credentials, "a");
    }

    #[test]
    fn test_merge_scalar_one_changes_name() {
        let base = make_payload("old", vec![], vec![], vec![]);
        let local = make_payload("old", vec![], vec![], vec![]);
        let remote = make_payload("new", vec![], vec![], vec![]);

        let merged = three_way_merge(&base, &local, &remote);
        assert_eq!(merged.name, "new");
    }

    #[test]
    fn test_merge_scalar_both_change_name_local_wins() {
        let base = make_payload("old", vec![], vec![], vec![]);
        let local = make_payload("A", vec![], vec![], vec![]);
        let remote = make_payload("B", vec![], vec![], vec![]);

        let merged = three_way_merge(&base, &local, &remote);
        assert_eq!(merged.name, "A");
    }

    #[test]
    fn test_merge_servers_and_members() {
        let s1 = make_server("s1", "Server1");
        let s2 = make_server("s2", "Server2");
        let m1 = make_member("pk1", "Alice", TeamRole::Admin);
        let m2 = make_member("pk2", "Bob", TeamRole::Member);

        let base = make_payload("t", vec![], vec![], vec![m1.clone()]);
        let local = make_payload("t", vec![], vec![s1.clone()], vec![m1.clone()]);
        let remote = make_payload("t", vec![], vec![s2.clone()], vec![m1.clone(), m2.clone()]);

        let merged = three_way_merge(&base, &local, &remote);
        assert_eq!(merged.servers.len(), 2);
        assert_eq!(merged.members.len(), 2);
        assert!(merged.servers.iter().any(|s| s.id == "s1"));
        assert!(merged.servers.iter().any(|s| s.id == "s2"));
        assert!(merged.members.iter().any(|m| m.public_key == "pk1"));
        assert!(merged.members.iter().any(|m| m.public_key == "pk2"));
    }

    #[test]
    fn test_merge_empty_base() {
        let x = make_integration("x", "cx");
        let y = make_integration("y", "cy");

        let base = make_payload("t", vec![], vec![], vec![]);
        let local = make_payload("t", vec![x.clone()], vec![], vec![]);
        let remote = make_payload("t", vec![y.clone()], vec![], vec![]);

        let merged = three_way_merge(&base, &local, &remote);
        assert_eq!(merged.integrations.len(), 2);
        assert!(merged.integrations.iter().any(|i| i.id == "x"));
        assert!(merged.integrations.iter().any(|i| i.id == "y"));
    }

    #[test]
    fn test_merge_one_deletes_other_adds() {
        let x = make_integration("x", "cx");
        let y = make_integration("y", "cy");
        let w = make_integration("w", "cw");
        let z = make_integration("z", "cz");

        let base = make_payload("t", vec![x.clone(), y.clone()], vec![], vec![]);
        let local = make_payload("t", vec![y.clone(), w.clone()], vec![], vec![]);
        let remote = make_payload("t", vec![x.clone(), z.clone()], vec![], vec![]);

        let merged = three_way_merge(&base, &local, &remote);
        assert_eq!(merged.integrations.len(), 2);
        assert!(merged.integrations.iter().any(|i| i.id == "w"));
        assert!(merged.integrations.iter().any(|i| i.id == "z"));
        assert!(!merged.integrations.iter().any(|i| i.id == "x"));
        assert!(!merged.integrations.iter().any(|i| i.id == "y"));
    }

    // =========================================================================
    // PAYLOADS_EQUAL TESTS
    // =========================================================================

    #[test]
    fn test_payloads_equal_identical() {
        let p = make_payload("t", vec![make_integration("x", "c")], vec![], vec![]);
        assert!(payloads_equal(&p, &p));
    }

    #[test]
    fn test_payloads_equal_different_ids() {
        let a = make_payload("t", vec![make_integration("x", "c")], vec![], vec![]);
        let b = make_payload("t", vec![make_integration("y", "c")], vec![], vec![]);
        assert!(!payloads_equal(&a, &b));
    }

    #[test]
    fn test_payloads_equal_same_ids_different_content() {
        let a = make_payload("t", vec![make_integration("x", "c1")], vec![], vec![]);
        let b = make_payload("t", vec![make_integration("x", "c2")], vec![], vec![]);
        assert!(!payloads_equal(&a, &b));
    }

    #[test]
    fn test_payloads_equal_different_ordering() {
        let a = make_payload(
            "t",
            vec![make_integration("x", "cx"), make_integration("y", "cy")],
            vec![],
            vec![],
        );
        let b = make_payload(
            "t",
            vec![make_integration("y", "cy"), make_integration("x", "cx")],
            vec![],
            vec![],
        );
        assert!(payloads_equal(&a, &b));
    }

    // =========================================================================
    // THREE_WAY_SCALAR TESTS
    // =========================================================================

    #[test]
    fn test_scalar_only_local_changed() {
        assert_eq!(three_way_scalar(&"old", &"new", &"old"), "new");
    }

    #[test]
    fn test_scalar_only_remote_changed() {
        assert_eq!(three_way_scalar(&"old", &"old", &"new"), "new");
    }

    #[test]
    fn test_scalar_both_changed_local_wins() {
        assert_eq!(three_way_scalar(&"old", &"A", &"B"), "A");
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
        let key_chain = KeyChainEntry::root(vk_b64.clone());

        // Post-removal members: only the admin remains.
        let members = vec![make_member(&admin_pubkey, "Admin", TeamRole::Admin)];

        let tombstone = create_tombstone_blob(
            &removed_pubkey,
            &members,
            "Team",
            &signing_key,
            &verifying_key,
            &key_chain,
            2,
        )
        .unwrap();

        // The removed member can decrypt + verify and observes itself absent.
        let decrypted = decrypt_team_blob(&tombstone, &removed_secret, Some(&vk_b64)).unwrap();
        assert_eq!(decrypted.version, 2);
        assert!(
            !decrypted
                .payload
                .members
                .iter()
                .any(|m| m.public_key == removed_pubkey)
        );
        assert!(!decrypted.is_admin);
        assert!(decrypted.payload.integrations.is_empty());
        assert!(decrypted.payload.servers.is_empty());

        // A non-recipient cannot decrypt the tombstone (it leaks no team data).
        assert!(decrypt_team_blob(&tombstone, &outsider_secret, Some(&vk_b64)).is_err());
    }

    #[test]
    fn tombstone_requires_valid_trusted_key_chain() {
        let admin_secret = crypto::test_helpers::generate_secret_key();
        let admin_pubkey = crypto::test_helpers::get_public_key(&admin_secret);
        let removed_secret = crypto::test_helpers::generate_secret_key();
        let removed_pubkey = crypto::test_helpers::get_public_key(&removed_secret);

        let (signing_key, verifying_key) = crypto::generate_signing_keypair().unwrap();
        let vk_b64 = crypto::verifying_key_to_base64(&verifying_key);
        let key_chain = KeyChainEntry::root(vk_b64);
        let members = vec![make_member(&admin_pubkey, "Admin", TeamRole::Admin)];

        let tombstone = create_tombstone_blob(
            &removed_pubkey,
            &members,
            "Team",
            &signing_key,
            &verifying_key,
            &key_chain,
            2,
        )
        .unwrap();

        // Verifying against an untrusted key fails the key-chain check.
        let (_, other_vk) = crypto::generate_signing_keypair().unwrap();
        let other_b64 = crypto::verifying_key_to_base64(&other_vk);
        assert!(decrypt_team_blob(&tombstone, &removed_secret, Some(&other_b64)).is_err());
    }
}
