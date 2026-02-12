//! Opaque team blob format for encrypted team data.
//!
//! Simplified version without groups - only Admin and Member roles.
//! Ported from key-blob project.

use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use serde::{Deserialize, Serialize};

use super::crypto;
use super::model::{Integration, Server, TeamMember, TeamRole};
use crate::error::{AppError, Result};

// =============================================================================
// CONSTANTS
// =============================================================================

pub const TOTAL_SLOTS: usize = 32;
pub const SLOT_PLAINTEXT_SIZE: usize = 4096;
pub const SLOT_CIPHERTEXT_SIZE: usize = 4500;
pub const SLOT_TYPE_USER: &str = "user_slot";

// =============================================================================
// FILE STRUCTURES
// =============================================================================

/// The opaque team.spin file structure.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpaqueTeamFile {
    pub version: u8,
    pub slots: Vec<String>,
    pub payload: String,
}

/// Decrypted slot content.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SlotContent {
    #[serde(rename = "type")]
    pub type_: String,
    /// Base64-encoded age secret key for decrypting the payload.
    pub payload_key: String,
    /// Whether this member is an admin.
    pub is_admin: bool,
    /// GitHub token for push access (admin only).
    pub repo_token: Option<String>,
}

impl SlotContent {
    pub fn role(&self) -> TeamRole {
        if self.is_admin {
            TeamRole::Admin
        } else {
            TeamRole::Member
        }
    }
}

/// Decrypted team payload.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TeamPayload {
    pub name: String,
    pub description: Option<String>,
    pub integrations: Vec<Integration>,
    pub servers: Vec<Server>,
    pub members: Vec<TeamMember>,
}

/// Complete decrypted team data.
#[derive(Debug, Clone)]
pub struct DecryptedTeam {
    pub slot_content: SlotContent,
    pub payload: TeamPayload,
}

// =============================================================================
// READING (DECRYPTION)
// =============================================================================

/// Decrypts a team blob using the user's secret key.
pub fn decrypt_team_blob(content: &str, secret_key: &str) -> Result<DecryptedTeam> {
    // 1. Parse the file
    let team_file: OpaqueTeamFile = serde_json::from_str(content)
        .map_err(|e| AppError::Crypto(format!("Failed to parse team.spin: {}", e)))?;

    // 2. Trial decryption to find our slot
    let slot_content = find_user_slot(&team_file.slots, secret_key)?;

    // 3. Decrypt payload with payload_key
    let payload = decrypt_payload(&team_file.payload, &slot_content.payload_key)?;

    Ok(DecryptedTeam {
        slot_content,
        payload,
    })
}

/// Trial decryption on all slots to find the user's slot.
fn find_user_slot(slots: &[String], secret_key: &str) -> Result<SlotContent> {
    for slot_b64 in slots {
        if let Ok(content) = try_decrypt_slot(slot_b64, secret_key) {
            return Ok(content);
        }
    }
    Err(AppError::AccessDenied(
        "No access to this team (no slot decryptable)".into(),
    ))
}

/// Attempts to decrypt a single slot.
fn try_decrypt_slot(slot_b64: &str, secret_key: &str) -> Result<SlotContent> {
    let slot_bytes = BASE64
        .decode(slot_b64)
        .map_err(|e| AppError::Crypto(format!("Base64 decode error: {}", e)))?;

    // Remove zero padding
    let unpadded = crypto::unpad_from_size(&slot_bytes);

    // Attempt decryption
    let decrypted = crypto::decrypt(&unpadded, secret_key)?;

    // Remove length-prefixed padding
    let content_bytes = crypto::unpad_with_length(&decrypted)?;

    // Parse JSON
    let content: SlotContent = serde_json::from_slice(&content_bytes)
        .map_err(|e| AppError::Crypto(format!("Failed to parse slot: {}", e)))?;

    if content.type_ != SLOT_TYPE_USER {
        return Err(AppError::Crypto("Invalid slot type".into()));
    }

    Ok(content)
}

/// Decrypts the payload with the payload key.
fn decrypt_payload(payload_b64: &str, payload_key: &str) -> Result<TeamPayload> {
    let encrypted = BASE64
        .decode(payload_b64)
        .map_err(|e| AppError::Crypto(format!("Base64 decode error: {}", e)))?;

    let decrypted = crypto::decrypt(&encrypted, payload_key)?;

    serde_json::from_slice(&decrypted)
        .map_err(|e| AppError::Crypto(format!("Failed to parse payload: {}", e)))
}

// =============================================================================
// WRITING (ENCRYPTION) - For creating/updating team blobs
// =============================================================================

/// Creates a user slot encrypted for a specific member.
pub fn create_user_slot(
    user_pubkey: &str,
    payload_key: &str,
    is_admin: bool,
    repo_token: Option<&str>,
) -> Result<String> {
    let content = SlotContent {
        type_: SLOT_TYPE_USER.to_string(),
        payload_key: payload_key.to_string(),
        is_admin,
        repo_token: repo_token.map(String::from),
    };

    let json = serde_json::to_vec(&content)
        .map_err(|e| AppError::Crypto(format!("Failed to serialize slot: {}", e)))?;

    // Pad with length prefix
    let padded = crypto::pad_with_length(&json, SLOT_PLAINTEXT_SIZE);

    // Encrypt for the user
    let encrypted = crypto::encrypt_binary(&padded, user_pubkey)?;

    // Pad to fixed size
    let final_padded = crypto::pad_to_size(&encrypted, SLOT_CIPHERTEXT_SIZE);

    Ok(BASE64.encode(&final_padded))
}

/// Creates a noise slot (indistinguishable from a real slot).
pub fn create_noise_slot() -> Result<String> {
    let noise = crypto::generate_noise_encrypted(SLOT_PLAINTEXT_SIZE)?;
    let padded = crypto::pad_to_size(&noise, SLOT_CIPHERTEXT_SIZE);
    Ok(BASE64.encode(&padded))
}

/// Encrypts the payload with the payload key.
pub fn encrypt_payload(payload: &TeamPayload, payload_key: &str) -> Result<String> {
    let json = serde_json::to_vec(payload)
        .map_err(|e| AppError::Crypto(format!("Failed to serialize payload: {}", e)))?;

    let payload_pubkey = crypto::get_public_key(payload_key)?;
    let encrypted = crypto::encrypt_binary(&json, &payload_pubkey)?;

    Ok(BASE64.encode(&encrypted))
}

/// Creates a complete team blob file.
pub fn create_team_blob(
    members: &[(String, TeamRole, Option<String>)], // (pubkey, role, repo_token)
    payload: &TeamPayload,
) -> Result<String> {
    // Generate a new payload key
    let payload_key = crypto::generate_secret_key();

    // Create slots for each member
    let mut slots: Vec<String> = members
        .iter()
        .map(|(pubkey, role, repo_token)| {
            create_user_slot(
                pubkey,
                &payload_key,
                *role == TeamRole::Admin,
                repo_token.as_deref(),
            )
        })
        .collect::<Result<Vec<_>>>()?;

    // Fill remaining slots with noise
    while slots.len() < TOTAL_SLOTS {
        slots.push(create_noise_slot()?);
    }

    // Shuffle slots using getrandom
    shuffle_slots(&mut slots)?;

    // Encrypt payload
    let encrypted_payload = encrypt_payload(payload, &payload_key)?;

    // Build the file
    let team_file = OpaqueTeamFile {
        version: 1,
        slots,
        payload: encrypted_payload,
    };

    serde_json::to_string_pretty(&team_file)
        .map_err(|e| AppError::Crypto(format!("Failed to serialize team file: {}", e)))
}

/// Shuffles slots using cryptographically secure randomness.
fn shuffle_slots(slots: &mut [String]) -> Result<()> {
    // Fisher-Yates shuffle with getrandom
    let len = slots.len();
    for i in (1..len).rev() {
        let mut buf = [0u8; 8];
        getrandom::fill(&mut buf)
            .map_err(|e| AppError::Crypto(format!("Random generation failed: {}", e)))?;
        let j = (u64::from_le_bytes(buf) as usize) % (i + 1);
        slots.swap(i, j);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_create_and_decrypt_team_blob() {
        // Generate test keys
        let admin_secret = crypto::generate_secret_key();
        let admin_pubkey = crypto::get_public_key(&admin_secret).unwrap();

        let member_secret = crypto::generate_secret_key();
        let member_pubkey = crypto::get_public_key(&member_secret).unwrap();

        // Create payload
        let payload = TeamPayload {
            name: "Test Team".to_string(),
            description: Some("A test team".to_string()),
            integrations: vec![],
            servers: vec![],
            members: vec![
                TeamMember {
                    public_key: admin_pubkey.clone(),
                    name: "Admin User".to_string(),
                    role: TeamRole::Admin,
                    added_at: "2025-01-01T00:00:00Z".to_string(),
                },
                TeamMember {
                    public_key: member_pubkey.clone(),
                    name: "Regular Member".to_string(),
                    role: TeamRole::Member,
                    added_at: "2025-01-01T00:00:00Z".to_string(),
                },
            ],
        };

        // Create members list
        let members = vec![
            (admin_pubkey, TeamRole::Admin, Some("ghp_token".to_string())),
            (member_pubkey, TeamRole::Member, None),
        ];

        // Create blob
        let blob_content = create_team_blob(&members, &payload).unwrap();

        // Admin can decrypt
        let decrypted_admin = decrypt_team_blob(&blob_content, &admin_secret).unwrap();
        assert_eq!(decrypted_admin.payload.name, "Test Team");
        assert!(decrypted_admin.slot_content.is_admin);
        assert_eq!(
            decrypted_admin.slot_content.repo_token,
            Some("ghp_token".to_string())
        );

        // Member can decrypt
        let decrypted_member = decrypt_team_blob(&blob_content, &member_secret).unwrap();
        assert_eq!(decrypted_member.payload.name, "Test Team");
        assert!(!decrypted_member.slot_content.is_admin);
        assert!(decrypted_member.slot_content.repo_token.is_none());

        // Random key cannot decrypt
        let random_secret = crypto::generate_secret_key();
        let result = decrypt_team_blob(&blob_content, &random_secret);
        assert!(result.is_err());
    }

    #[test]
    fn test_slot_count_is_always_32() {
        let secret = crypto::generate_secret_key();
        let pubkey = crypto::get_public_key(&secret).unwrap();

        let payload = TeamPayload {
            name: "Test".to_string(),
            description: None,
            integrations: vec![],
            servers: vec![],
            members: vec![TeamMember {
                public_key: pubkey.clone(),
                name: "Test User".to_string(),
                role: TeamRole::Admin,
                added_at: "2025-01-01T00:00:00Z".to_string(),
            }],
        };

        // Only 1 member
        let members = vec![(pubkey, TeamRole::Admin, None)];
        let blob_content = create_team_blob(&members, &payload).unwrap();

        let file: OpaqueTeamFile = serde_json::from_str(&blob_content).unwrap();
        assert_eq!(file.slots.len(), TOTAL_SLOTS);
    }
}
