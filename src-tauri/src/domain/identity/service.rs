//! Identity service - age keypair operations.
//!
//! Pure functions for key generation and derivation,
//! plus keychain integration via the credentials module.

use age::secrecy::ExposeSecret;
use age::x25519::Identity;

use crate::domain::integrations::credentials;
use crate::error::{AppError, Result};

/// Keychain key for storing the age private key.
const AGE_PRIVATE_KEY: &str = "age_private_key";

/// A keypair containing both public and private keys as strings.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyPair {
    pub public_key: String,
    pub private_key: String,
}

/// Generates a new age keypair.
///
/// This is a pure function that creates a new random keypair
/// without persisting anything.
pub fn generate_keypair() -> KeyPair {
    let identity = Identity::generate();
    let public_key = identity.to_public().to_string();
    let private_key = identity.to_string().expose_secret().to_string();

    KeyPair {
        public_key,
        private_key,
    }
}

/// Saves a private key to the OS keychain.
///
/// Validates the key format before saving.
pub fn save_private_key(key: &str) -> Result<()> {
    // Validate the key format before saving
    key.parse::<Identity>()
        .map_err(|_| AppError::Identity("Clé privée age invalide".into()))?;

    credentials::set_credential(AGE_PRIVATE_KEY, key)
}

/// Retrieves the private key from the OS keychain.
pub fn get_private_key() -> Result<Option<String>> {
    credentials::get_credential(AGE_PRIVATE_KEY)
}

/// Checks if a private key exists in the OS keychain.
pub fn has_private_key() -> Result<bool> {
    credentials::has_credential(AGE_PRIVATE_KEY)
}

/// Derives the public key from a private key string.
///
/// Parses the private key and extracts its corresponding public key.
pub fn derive_public_key(private_key: &str) -> Result<String> {
    let identity: Identity = private_key
        .parse()
        .map_err(|_| AppError::Identity("Clé privée age invalide".into()))?;

    Ok(identity.to_public().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_generate_keypair() {
        let kp = generate_keypair();

        // Public key should start with "age1"
        assert!(kp.public_key.starts_with("age1"));

        // Private key should start with "AGE-SECRET-KEY-1"
        assert!(kp.private_key.starts_with("AGE-SECRET-KEY-1"));
    }

    #[test]
    fn test_derive_public_key() {
        let kp = generate_keypair();

        let derived = derive_public_key(&kp.private_key).unwrap();
        assert_eq!(derived, kp.public_key);
    }

    #[test]
    fn test_derive_invalid_key() {
        let result = derive_public_key("invalid-key");
        assert!(result.is_err());
    }
}
