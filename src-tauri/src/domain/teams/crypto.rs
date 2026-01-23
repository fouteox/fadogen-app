//! Cryptographic utilities for team blob encryption/decryption.
//!
//! Ported from key-blob project, simplified for Spin.

use std::io::{Read, Write};

use age::{
    armor::ArmoredReader,
    secrecy::ExposeSecret,
    x25519::{Identity, Recipient},
    Decryptor, Encryptor,
};

use crate::error::{AppError, Result};

/// Generates a new age secret key.
pub fn generate_secret_key() -> String {
    let identity = Identity::generate();
    identity.to_string().expose_secret().to_string()
}

/// Parses an age secret key string into an Identity.
pub fn parse_identity(secret_key: &str) -> Result<Identity> {
    secret_key
        .parse()
        .map_err(|_| AppError::Crypto("Invalid age secret key".into()))
}

/// Derives the public key from a secret key.
pub fn get_public_key(secret_key: &str) -> Result<String> {
    let identity = parse_identity(secret_key)?;
    Ok(identity.to_public().to_string())
}

/// Parses an age public key string into a Recipient.
pub fn parse_recipient(public_key: &str) -> Result<Recipient> {
    public_key
        .parse()
        .map_err(|_| AppError::Crypto("Invalid age public key".into()))
}

/// Decrypts data with an age secret key (supports both binary and armored formats).
pub fn decrypt(encrypted_data: &[u8], secret_key: &str) -> Result<Vec<u8>> {
    let identity = parse_identity(secret_key)?;
    decrypt_with_identity(encrypted_data, &identity)
}

/// Internal helper to decrypt with an identity.
fn decrypt_with_identity(
    encrypted_data: &[u8],
    identity: &dyn age::Identity,
) -> Result<Vec<u8>> {
    let is_armored = encrypted_data.starts_with(b"-----BEGIN AGE");
    let mut decrypted = vec![];

    if is_armored {
        let decryptor = Decryptor::new(ArmoredReader::new(encrypted_data))
            .map_err(|e| AppError::Crypto(format!("Failed to create decryptor: {}", e)))?;
        decryptor
            .decrypt(std::iter::once(identity))
            .map_err(|e| AppError::Crypto(format!("Decryption failed: {}", e)))?
            .read_to_end(&mut decrypted)
            .map_err(|e| AppError::Crypto(format!("Read failed: {}", e)))?;
    } else {
        let decryptor = Decryptor::new(encrypted_data)
            .map_err(|e| AppError::Crypto(format!("Failed to create decryptor: {}", e)))?;
        decryptor
            .decrypt(std::iter::once(identity))
            .map_err(|e| AppError::Crypto(format!("Decryption failed: {}", e)))?
            .read_to_end(&mut decrypted)
            .map_err(|e| AppError::Crypto(format!("Read failed: {}", e)))?;
    }

    Ok(decrypted)
}

/// Encrypts data for a recipient (binary format, more compact).
pub fn encrypt_binary(data: &[u8], recipient_public_key: &str) -> Result<Vec<u8>> {
    let recipient = parse_recipient(recipient_public_key)?;

    let encryptor =
        Encryptor::with_recipients(std::iter::once(&recipient as &dyn age::Recipient))
            .map_err(|e| AppError::Crypto(format!("Failed to create encryptor: {}", e)))?;

    let mut encrypted = vec![];
    let mut writer = encryptor
        .wrap_output(&mut encrypted)
        .map_err(|e| AppError::Crypto(format!("Wrap output failed: {}", e)))?;

    writer
        .write_all(data)
        .map_err(|e| AppError::Crypto(format!("Write failed: {}", e)))?;

    writer
        .finish()
        .map_err(|e| AppError::Crypto(format!("Finalization failed: {}", e)))?;

    Ok(encrypted)
}

/// Generates encrypted noise (indistinguishable from a real encrypted slot).
pub fn generate_noise_encrypted(size: usize) -> Result<Vec<u8>> {
    // Generate a throwaway key
    let throwaway_key = generate_secret_key();
    let throwaway_pub = get_public_key(&throwaway_key)?;

    // Generate random noise
    let mut noise = vec![0u8; size];
    getrandom::fill(&mut noise)
        .map_err(|e| AppError::Crypto(format!("Failed to generate noise: {}", e)))?;

    // Encrypt for throwaway key (result is indistinguishable from real encryption)
    encrypt_binary(&noise, &throwaway_pub)
}

// =============================================================================
// PADDING FUNCTIONS
// =============================================================================

/// Pads data with a 4-byte big-endian length prefix.
/// Format: [len_u32_be][data][zeros...]
pub fn pad_with_length(data: &[u8], target_size: usize) -> Vec<u8> {
    let len = data.len() as u32;
    let mut padded = len.to_be_bytes().to_vec(); // 4 bytes length prefix
    padded.extend_from_slice(data);
    padded.resize(target_size, 0);
    padded
}

/// Removes the length-prefixed padding.
pub fn unpad_with_length(data: &[u8]) -> Result<Vec<u8>> {
    if data.len() < 4 {
        return Err(AppError::Crypto(
            "Data too short for length prefix".into(),
        ));
    }
    let len = u32::from_be_bytes([data[0], data[1], data[2], data[3]]) as usize;
    if len + 4 > data.len() {
        return Err(AppError::Crypto(format!(
            "Invalid length: {} > {}",
            len,
            data.len() - 4
        )));
    }
    Ok(data[4..4 + len].to_vec())
}

/// Pads data to a fixed size with zeros.
pub fn pad_to_size(data: &[u8], target_size: usize) -> Vec<u8> {
    let mut padded = data.to_vec();
    if padded.len() < target_size {
        padded.resize(target_size, 0);
    }
    padded
}

/// Removes trailing zeros padding.
pub fn unpad_from_size(data: &[u8]) -> Vec<u8> {
    let end = data
        .iter()
        .rposition(|&b| b != 0)
        .map(|i| i + 1)
        .unwrap_or(0);
    data[..end].to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_generate_and_derive_key() {
        let secret_key = generate_secret_key();
        assert!(secret_key.starts_with("AGE-SECRET-KEY-1"));

        let public_key = get_public_key(&secret_key).unwrap();
        assert!(public_key.starts_with("age1"));
    }

    #[test]
    fn test_encrypt_decrypt_roundtrip() {
        let secret_key = generate_secret_key();
        let public_key = get_public_key(&secret_key).unwrap();

        let plaintext = b"Hello, World!";
        let encrypted = encrypt_binary(plaintext, &public_key).unwrap();
        let decrypted = decrypt(&encrypted, &secret_key).unwrap();

        assert_eq!(decrypted, plaintext);
    }

    #[test]
    fn test_padding_with_length() {
        let data = b"test data";
        let padded = pad_with_length(data, 100);

        assert_eq!(padded.len(), 100);
        assert_eq!(&padded[0..4], &(data.len() as u32).to_be_bytes());

        let unpadded = unpad_with_length(&padded).unwrap();
        assert_eq!(unpadded, data);
    }

    #[test]
    fn test_padding_to_size() {
        let data = b"test";
        let padded = pad_to_size(data, 100);

        assert_eq!(padded.len(), 100);
        assert_eq!(&padded[..4], data);
        assert!(padded[4..].iter().all(|&b| b == 0));

        let unpadded = unpad_from_size(&padded);
        assert_eq!(unpadded, data);
    }

    #[test]
    fn test_noise_generation() {
        let noise1 = generate_noise_encrypted(100).unwrap();
        let noise2 = generate_noise_encrypted(100).unwrap();

        // Both should be valid age encrypted data (starts with age header)
        assert!(!noise1.is_empty());
        assert!(!noise2.is_empty());
        // They should be different (random)
        assert_ne!(noise1, noise2);
    }
}
