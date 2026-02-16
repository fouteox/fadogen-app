//! Double-envelope team blob format with Ed25519 signatures.
//!
//! Outer envelope: AGE-encrypted for all members.
//! Inner envelope: AGE-encrypted team signing key for admins only.

use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use serde::{Deserialize, Serialize};

use super::crypto;
use super::model::{Integration, Server, TeamMember, TeamRole};
use crate::error::{AppError, Result};

// =============================================================================
// FILE STRUCTURES
// =============================================================================

/// Entry in the key rotation chain.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyChainEntry {
    /// The verifying key (Base64-encoded 32 bytes).
    pub verifying_key: String,
    /// The previous key that authorized this one (None for the original key).
    pub signed_by: Option<String>,
}

impl KeyChainEntry {
    /// Creates a single-entry key chain for the original (root) verifying key.
    pub fn root(verifying_key: String) -> Vec<Self> {
        vec![Self {
            verifying_key,
            signed_by: None,
        }]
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

/// P2P sync metadata embedded in .spin files (transport-only, per-export).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncMetadata {
    /// Known iroh NodeIds for bootstrapping.
    pub bootstrap_nodes: Vec<String>,
}

/// The outer file format (team.spin).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamBlobFile {
    /// Base64-encoded AGE-encrypted TeamBlobInner.
    pub data: String,
    /// P2P sync metadata (present when team has sync enabled).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync: Option<SyncMetadata>,
}

/// Decrypted team payload.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamPayload {
    pub name: String,
    pub description: Option<String>,
    /// Gossip topic ID (hex 32 bytes). Present once P2P sync is enabled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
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
}

// =============================================================================
// CREATION
// =============================================================================

/// Creates a complete team blob file.
///
/// `members` contains all team members with their AGE public keys.
/// `signing_key` is the team's Ed25519 signing key (held by admin).
/// `verifying_key` is the corresponding Ed25519 verifying key.
/// `key_chain` is the key rotation chain.
/// `version` is the monotonic version counter.
pub fn create_team_blob(
    members: &[TeamMember],
    payload: &TeamPayload,
    signing_key: &ed25519_dalek::SigningKey,
    verifying_key: &ed25519_dalek::VerifyingKey,
    key_chain: &[KeyChainEntry],
    version: u64,
) -> Result<String> {
    // 1. Serialize payload
    let payload_bytes = serde_json::to_vec(payload)
        .map_err(|e| AppError::Crypto(format!("Failed to serialize payload: {}", e)))?;

    // 2. Build signed message: version (8 bytes BE) || payload_bytes
    let mut signed_data = version.to_be_bytes().to_vec();
    signed_data.extend_from_slice(&payload_bytes);
    let signature = crypto::sign(&signed_data, signing_key);

    // 3. Encrypt signing key for admins only (inner AGE envelope)
    let admin_pubkeys: Vec<&str> = members
        .iter()
        .filter(|m| m.role == TeamRole::Admin)
        .map(|m| m.public_key.as_str())
        .collect();

    if admin_pubkeys.is_empty() {
        return Err(AppError::Crypto(
            "At least one admin is required".into(),
        ));
    }

    let signing_key_bytes = signing_key.to_bytes();
    let admin_envelope_bytes =
        crypto::encrypt_for_recipients(&signing_key_bytes, &admin_pubkeys)?;

    // 4. Assemble TeamBlobInner
    let inner = TeamBlobInner {
        signature: BASE64.encode(signature),
        version,
        team_verifying_key: crypto::verifying_key_to_base64(verifying_key),
        key_chain: key_chain.to_vec(),
        raw_payload: BASE64.encode(&payload_bytes),
        admin_envelope: BASE64.encode(&admin_envelope_bytes),
    };

    // 5. Serialize inner
    let inner_bytes = serde_json::to_vec(&inner)
        .map_err(|e| AppError::Crypto(format!("Failed to serialize inner: {}", e)))?;

    // 6. Encrypt for all members (outer AGE envelope)
    let all_pubkeys: Vec<&str> = members.iter().map(|m| m.public_key.as_str()).collect();
    let outer_encrypted = crypto::encrypt_for_recipients(&inner_bytes, &all_pubkeys)?;

    // 7. Pad to 4 KB step
    let padded = crypto::pad_to_step(&outer_encrypted, 4096);

    // 8. Encode and wrap
    let blob_file = TeamBlobFile {
        data: BASE64.encode(&padded),
        sync: None,
    };

    serde_json::to_string_pretty(&blob_file)
        .map_err(|e| AppError::Crypto(format!("Failed to serialize blob file: {}", e)))
}

// =============================================================================
// DECRYPTION
// =============================================================================

/// Decrypts a team blob using the user's age secret key.
///
/// If `trusted_verifying_key` is provided, validates the key chain against it.
pub fn decrypt_team_blob(
    content: &str,
    secret_key: &str,
    trusted_verifying_key: Option<&str>,
) -> Result<DecryptedTeam> {
    // 1. Parse TeamBlobFile
    let blob_file: TeamBlobFile = serde_json::from_str(content)
        .map_err(|e| AppError::Crypto(format!("Failed to parse team.spin: {}", e)))?;

    // 2. Decode Base64
    let padded = BASE64
        .decode(&blob_file.data)
        .map_err(|e| AppError::Crypto(format!("Base64 decode error: {}", e)))?;

    // 3. Unpad
    let outer_encrypted = crypto::unpad_from_step(&padded)?;

    // 4. Decrypt outer AGE envelope
    let inner_bytes = crypto::decrypt(&outer_encrypted, secret_key)?;

    // 5. Parse TeamBlobInner
    let inner: TeamBlobInner = serde_json::from_slice(&inner_bytes)
        .map_err(|e| AppError::Crypto(format!("Failed to parse inner: {}", e)))?;

    // 6. Validate key chain if trusted key provided
    if let Some(trusted_key_b64) = trusted_verifying_key {
        if !verify_key_chain(&inner.key_chain, trusted_key_b64, &inner.team_verifying_key) {
            return Err(AppError::SignatureInvalid(
                "Key chain verification failed".into(),
            ));
        }
    }

    // 7. Decode raw payload bytes and verify Ed25519 signature
    let payload_bytes = BASE64
        .decode(&inner.raw_payload)
        .map_err(|e| AppError::Crypto(format!("Invalid raw_payload base64: {}", e)))?;

    let verifying_key = crypto::verifying_key_from_base64(&inner.team_verifying_key)?;
    let mut signed_data = inner.version.to_be_bytes().to_vec();
    signed_data.extend_from_slice(&payload_bytes);

    let sig_bytes = BASE64
        .decode(&inner.signature)
        .map_err(|e| AppError::Crypto(format!("Invalid signature base64: {}", e)))?;
    let sig_array: [u8; 64] = sig_bytes
        .try_into()
        .map_err(|_| AppError::SignatureInvalid("Signature must be 64 bytes".into()))?;

    if !crypto::verify_signature(&signed_data, &sig_array, &verifying_key) {
        return Err(AppError::SignatureInvalid(
            "Ed25519 signature verification failed".into(),
        ));
    }

    // 8. Deserialize the verified payload
    let payload: TeamPayload = serde_json::from_slice(&payload_bytes)
        .map_err(|e| AppError::Crypto(format!("Failed to parse payload: {}", e)))?;

    // 9. Try to decrypt admin envelope (inner AGE)
    let admin_envelope_bytes = BASE64
        .decode(&inner.admin_envelope)
        .map_err(|e| AppError::Crypto(format!("Invalid admin envelope base64: {}", e)))?;

    let (is_admin, team_signing_key) = match crypto::decrypt(&admin_envelope_bytes, secret_key) {
        Ok(sk_bytes) => {
            let sk_b64 = BASE64.encode(&sk_bytes);
            (true, Some(sk_b64))
        }
        Err(_) => (false, None),
    };

    Ok(DecryptedTeam {
        payload,
        is_admin,
        version: inner.version,
        team_verifying_key: inner.team_verifying_key,
        team_signing_key,
    })
}

// =============================================================================
// KEY CHAIN VERIFICATION
// =============================================================================

/// Verifies the key chain from a trusted key to the current key.
///
/// The chain must form a path from `trusted_key` to `current_key`.
/// For the initial case (no rotation), the chain has one entry whose
/// verifying_key matches both trusted and current.
pub fn verify_key_chain(
    key_chain: &[KeyChainEntry],
    trusted_key: &str,
    current_key: &str,
) -> bool {
    if key_chain.is_empty() {
        return false;
    }

    // The first entry must be the original key (signed_by = None)
    let first = &key_chain[0];
    if first.signed_by.is_some() || first.verifying_key != trusted_key {
        return false;
    }

    // Walk the chain: each entry must be signed by the previous
    for window in key_chain.windows(2) {
        let prev = &window[0];
        let next = &window[1];
        if next.signed_by.as_deref() != Some(&prev.verifying_key) {
            return false;
        }
    }

    // The last entry must be the current key
    let last = &key_chain[key_chain.len() - 1];
    last.verifying_key == current_key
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

    #[test]
    fn test_create_and_decrypt_team_blob() {
        let admin_secret = crypto::test_helpers::generate_secret_key();
        let admin_pubkey = crypto::test_helpers::get_public_key(&admin_secret);

        let member_secret = crypto::test_helpers::generate_secret_key();
        let member_pubkey = crypto::test_helpers::get_public_key(&member_secret);

        let (signing_key, verifying_key) = crypto::generate_signing_keypair().unwrap();

        let (payload, members) = make_test_payload(&admin_pubkey, &member_pubkey);

        let key_chain = vec![KeyChainEntry {
            verifying_key: crypto::verifying_key_to_base64(&verifying_key),
            signed_by: None,
        }];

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

        let members = vec![TeamMember {
            public_key: admin_pubkey.clone(),
            name: "Admin".to_string(),
            role: TeamRole::Admin,
            added_at: "2025-01-01T00:00:00Z".to_string(),
        }];

        let payload = TeamPayload {
            name: "Signed Team".to_string(),
            description: None,
            topic_id: None,
            integrations: vec![],
            servers: vec![],
            members: members.clone(),
        };

        let key_chain = vec![KeyChainEntry {
            verifying_key: vk_b64.clone(),
            signed_by: None,
        }];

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

    #[test]
    fn test_key_chain_verification() {
        let vk1 = "key1_base64";
        let vk2 = "key2_base64";

        // Simple chain (no rotation)
        let chain = vec![KeyChainEntry {
            verifying_key: vk1.to_string(),
            signed_by: None,
        }];
        assert!(verify_key_chain(&chain, vk1, vk1));
        assert!(!verify_key_chain(&chain, vk2, vk1));

        // Rotation chain
        let chain = vec![
            KeyChainEntry {
                verifying_key: vk1.to_string(),
                signed_by: None,
            },
            KeyChainEntry {
                verifying_key: vk2.to_string(),
                signed_by: Some(vk1.to_string()),
            },
        ];
        assert!(verify_key_chain(&chain, vk1, vk2));
        assert!(!verify_key_chain(&chain, vk2, vk2));
    }
}
