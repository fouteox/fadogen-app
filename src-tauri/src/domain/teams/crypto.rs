//! Cryptographic utilities for team blob encryption/decryption.
//!
//! Provides hybrid post-quantum age encryption (single and multi-recipient) and
//! Ed25519 signing.

use std::io::{Read, Write};

use age::{
    Decryptor, Encryptor,
    armor::ArmoredReader,
    pq::{Identity, Recipient},
};
use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use ed25519_dalek::{Signer, Verifier};

use super::error::{Result, TeamError};

// =============================================================================
// AGE KEY MANAGEMENT
// =============================================================================

/// Parses an age secret key string into an Identity.
pub fn parse_identity(secret_key: &str) -> Result<Identity> {
    secret_key
        .parse()
        .map_err(|_| TeamError::Crypto("Invalid age secret key".into()))
}

/// Parses an age public key string into a Recipient.
pub fn parse_recipient(public_key: &str) -> Result<Recipient> {
    public_key
        .parse()
        .map_err(|_| TeamError::Crypto("Invalid age public key".into()))
}

/// Derives the age public key (recipient string) from an age secret key.
pub fn public_key_from_secret(secret_key: &str) -> Result<String> {
    Ok(parse_identity(secret_key)?.to_public().to_string())
}

// =============================================================================
// AGE ENCRYPTION / DECRYPTION
// =============================================================================

/// Decrypts data with an age secret key (supports both binary and armored formats).
pub fn decrypt(encrypted_data: &[u8], secret_key: &str) -> Result<Vec<u8>> {
    let identity = parse_identity(secret_key)?;
    decrypt_with_identity(encrypted_data, &identity)
}

fn decrypt_with_identity(encrypted_data: &[u8], identity: &dyn age::Identity) -> Result<Vec<u8>> {
    let reader: Box<dyn std::io::BufRead> = if encrypted_data.starts_with(b"-----BEGIN AGE") {
        Box::new(std::io::BufReader::new(ArmoredReader::new(encrypted_data)))
    } else {
        Box::new(encrypted_data)
    };

    let decryptor = Decryptor::new(reader)
        .map_err(|e| TeamError::Crypto(format!("Failed to create decryptor: {}", e)))?;

    let mut decrypted = vec![];
    decryptor
        .decrypt(std::iter::once(identity))
        .map_err(|e| TeamError::Crypto(format!("Decryption failed: {}", e)))?
        .read_to_end(&mut decrypted)
        .map_err(|e| TeamError::Crypto(format!("Read failed: {}", e)))?;

    Ok(decrypted)
}

/// Encrypts data for multiple recipients at once (binary format).
pub fn encrypt_for_recipients(data: &[u8], recipient_pubkeys: &[&str]) -> Result<Vec<u8>> {
    let recipients: Vec<Recipient> = recipient_pubkeys
        .iter()
        .map(|pk| parse_recipient(pk))
        .collect::<Result<Vec<_>>>()?;

    let recipient_refs: Vec<&dyn age::Recipient> = recipients
        .iter()
        .map(|r| r as &dyn age::Recipient)
        .collect();

    let encryptor = Encryptor::with_recipients(recipient_refs.into_iter())
        .map_err(|e| TeamError::Crypto(format!("Failed to create encryptor: {}", e)))?;

    let mut encrypted = vec![];
    let mut writer = encryptor
        .wrap_output(&mut encrypted)
        .map_err(|e| TeamError::Crypto(format!("Wrap output failed: {}", e)))?;

    writer
        .write_all(data)
        .map_err(|e| TeamError::Crypto(format!("Write failed: {}", e)))?;

    writer
        .finish()
        .map_err(|e| TeamError::Crypto(format!("Finalization failed: {}", e)))?;

    Ok(encrypted)
}

// =============================================================================
// ED25519 SIGNING
// =============================================================================

/// Generates a new Ed25519 signing keypair.
pub fn generate_signing_keypair() -> Result<(ed25519_dalek::SigningKey, ed25519_dalek::VerifyingKey)>
{
    let mut seed = [0u8; 32];
    getrandom::fill(&mut seed)
        .map_err(|e| TeamError::Crypto(format!("Failed to generate random seed: {}", e)))?;
    let signing_key = ed25519_dalek::SigningKey::from_bytes(&seed);
    let verifying_key = signing_key.verifying_key();
    Ok((signing_key, verifying_key))
}

/// Builds an Ed25519 signing keypair from a 32-byte seed, e.g. the per-member
/// signing identity from
/// [`identity::derive_signing_identity_seed`](crate::domain::identity::service::derive_signing_identity_seed).
/// Deterministic: the same seed always yields the same keypair.
pub fn signing_keypair_from_seed(
    seed: &[u8; 32],
) -> (ed25519_dalek::SigningKey, ed25519_dalek::VerifyingKey) {
    let signing_key = ed25519_dalek::SigningKey::from_bytes(seed);
    let verifying_key = signing_key.verifying_key();
    (signing_key, verifying_key)
}

/// Signs data with an Ed25519 signing key.
pub fn sign(data: &[u8], signing_key: &ed25519_dalek::SigningKey) -> [u8; 64] {
    signing_key.sign(data).to_bytes()
}

/// Verifies an Ed25519 signature.
pub fn verify_signature(
    data: &[u8],
    signature: &[u8; 64],
    verifying_key: &ed25519_dalek::VerifyingKey,
) -> bool {
    let sig = ed25519_dalek::Signature::from_bytes(signature);
    verifying_key.verify(data, &sig).is_ok()
}

/// Deserializes an Ed25519 signing key from Base64.
pub fn signing_key_from_base64(b64: &str) -> Result<ed25519_dalek::SigningKey> {
    let bytes = BASE64
        .decode(b64)
        .map_err(|e| TeamError::Crypto(format!("Invalid base64 signing key: {}", e)))?;
    let bytes: [u8; 32] = bytes
        .try_into()
        .map_err(|_| TeamError::Crypto("Signing key must be 32 bytes".into()))?;
    Ok(ed25519_dalek::SigningKey::from_bytes(&bytes))
}

/// Serializes an Ed25519 verifying key to Base64.
pub fn verifying_key_to_base64(key: &ed25519_dalek::VerifyingKey) -> String {
    BASE64.encode(key.to_bytes())
}

/// Deserializes an Ed25519 verifying key from Base64.
pub fn verifying_key_from_base64(b64: &str) -> Result<ed25519_dalek::VerifyingKey> {
    let bytes = BASE64
        .decode(b64)
        .map_err(|e| TeamError::Crypto(format!("Invalid base64 verifying key: {}", e)))?;
    let bytes: [u8; 32] = bytes
        .try_into()
        .map_err(|_| TeamError::Crypto("Verifying key must be 32 bytes".into()))?;
    ed25519_dalek::VerifyingKey::from_bytes(&bytes)
        .map_err(|e| TeamError::Crypto(format!("Invalid verifying key: {}", e)))
}

// =============================================================================
// CONSTANT-TIME COMPARISON
// =============================================================================

/// Constant-time equality comparison for strings (timing-attack resistant).
/// Note: length leak via early return is acceptable for fixed-size verification codes.
pub fn constant_time_eq(a: &str, b: &str) -> bool {
    let a = a.as_bytes();
    let b = b.as_bytes();
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

// =============================================================================
// HASHING
// =============================================================================

/// Computes the SHA-256 hash of data (raw 32 bytes).
pub fn sha256(data: &[u8]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(data);
    hasher.finalize().into()
}

/// Computes the SHA-256 hash of data and returns it as a hex string.
pub fn sha256_hex(data: &[u8]) -> String {
    hex::encode(sha256(data))
}

// =============================================================================
// PADDING
// =============================================================================

/// Pads data to the next multiple of `step` bytes.
/// Uses a 4-byte big-endian length prefix so the original size can be recovered.
pub fn pad_to_step(data: &[u8], step: usize) -> Vec<u8> {
    let total_with_prefix = 4 + data.len();
    let padded_size = total_with_prefix.div_ceil(step) * step;
    let mut buf = Vec::with_capacity(padded_size);
    buf.extend_from_slice(&(data.len() as u32).to_be_bytes());
    buf.extend_from_slice(data);
    buf.resize(padded_size, 0);
    buf
}

/// Removes step-padding by reading the 4-byte length prefix.
pub fn unpad_from_step(data: &[u8]) -> Result<Vec<u8>> {
    if data.len() < 4 {
        return Err(TeamError::Crypto("Padded data too short".into()));
    }
    let len = u32::from_be_bytes([data[0], data[1], data[2], data[3]]) as usize;
    if 4 + len > data.len() {
        return Err(TeamError::Crypto(format!(
            "Invalid padding length: {} > {}",
            len,
            data.len() - 4
        )));
    }
    Ok(data[4..4 + len].to_vec())
}

#[cfg(test)]
pub mod test_helpers {
    use super::*;
    use age::secrecy::ExposeSecret;

    pub fn generate_secret_key() -> String {
        let identity = Identity::generate();
        identity.to_string().expose_secret().to_string()
    }

    pub fn get_public_key(secret_key: &str) -> String {
        super::public_key_from_secret(secret_key).unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use test_helpers::*;

    #[test]
    fn test_multi_recipient_encryption() {
        let sk1 = generate_secret_key();
        let pk1 = get_public_key(&sk1);
        let sk2 = generate_secret_key();
        let pk2 = get_public_key(&sk2);

        let plaintext = b"shared secret";
        let encrypted = encrypt_for_recipients(plaintext, &[&pk1, &pk2]).unwrap();

        assert_eq!(decrypt(&encrypted, &sk1).unwrap(), plaintext);
        assert_eq!(decrypt(&encrypted, &sk2).unwrap(), plaintext);

        let sk3 = generate_secret_key();
        assert!(decrypt(&encrypted, &sk3).is_err());
    }

    #[test]
    fn test_signing_roundtrip() {
        let (signing_key, verifying_key) = generate_signing_keypair().unwrap();
        let data = b"important data";

        let sig = sign(data, &signing_key);
        assert!(verify_signature(data, &sig, &verifying_key));
        assert!(!verify_signature(b"tampered", &sig, &verifying_key));
    }

    #[test]
    fn signing_keypair_from_seed_is_stable_and_usable() {
        let seed = [7u8; 32];
        let (sk1, vk1) = signing_keypair_from_seed(&seed);
        let (_sk2, vk2) = signing_keypair_from_seed(&seed);
        assert_eq!(
            vk1.to_bytes(),
            vk2.to_bytes(),
            "same seed → same verifying key (stable pin)"
        );

        // The derived key signs and verifies like any control-plane authority key.
        let sig = sign(b"membership-op", &sk1);
        assert!(verify_signature(b"membership-op", &sig, &vk1));
        assert!(!verify_signature(b"tampered", &sig, &vk1));

        // A different seed yields a different identity.
        let (_sk3, vk3) = signing_keypair_from_seed(&[8u8; 32]);
        assert_ne!(vk1.to_bytes(), vk3.to_bytes());
    }

    #[test]
    fn test_pad_to_step() {
        let data = b"test data";
        let padded = pad_to_step(data, 4096);

        assert_eq!(padded.len(), 4096);
        let unpadded = unpad_from_step(&padded).unwrap();
        assert_eq!(unpadded, data);
    }

    #[test]
    fn test_pad_to_step_exact_boundary() {
        let data = vec![0xAB; 4092]; // 4 + 4092 = 4096 exactly
        let padded = pad_to_step(&data, 4096);
        assert_eq!(padded.len(), 4096);
        assert_eq!(unpad_from_step(&padded).unwrap(), data);
    }

    #[test]
    fn test_pad_to_step_exceeds_one_block() {
        let data = vec![0xCD; 5000]; // 4 + 5000 = 5004 → next multiple of 4096 = 8192
        let padded = pad_to_step(&data, 4096);
        assert_eq!(padded.len(), 8192);
        assert_eq!(unpad_from_step(&padded).unwrap(), data);
    }
}
