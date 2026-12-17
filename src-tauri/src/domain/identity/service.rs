//! Identity service - age keypair operations with BIP-39 mnemonic support.
//!
//! Pure functions for key generation via mnemonic seed phrases,
//! plus keychain integration via the credentials module.

use age::pq::Identity;
use bech32::{Bech32, Hrp};
use hkdf::Hkdf;
use sha2::Sha256;

use super::error::{IdentityError, Result};
use crate::infra::keychain as credentials;

/// Keychain key for storing the age private key.
const AGE_PRIVATE_KEY: &str = "age_private_key";

/// HKDF salt for deterministic derivation.
const HKDF_SALT: &[u8] = b"fadogen";

/// HKDF info for age identity derivation.
const HKDF_INFO: &[u8] = b"age-identity-v1";

/// HKDF info for personal topic ID derivation.
const PERSONAL_TOPIC_INFO: &[u8] = b"fadogen:sync:personal-topic-v1";

/// HKDF info for the per-member Ed25519 signing-identity seed.
const SIGNING_IDENTITY_INFO: &[u8] = b"fadogen:identity:member-signing-v1";

/// A generated identity containing the public key, mnemonic phrase, and private key.
#[derive(Clone, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GeneratedIdentity {
    pub public_key: String,
    pub mnemonic: String,
    #[serde(skip)]
    pub private_key: String,
}

impl std::fmt::Debug for GeneratedIdentity {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("GeneratedIdentity")
            .field("public_key", &self.public_key)
            .finish_non_exhaustive()
    }
}

/// Generates a new 12-word BIP-39 mnemonic phrase.
pub fn generate_mnemonic() -> Result<String> {
    let mnemonic = bip39::Mnemonic::generate(bip39::WordCount::Words12)
        .map_err(|e| IdentityError::Identity(format!("Failed to create mnemonic: {e}")))?;

    Ok(mnemonic.to_string())
}

/// Derives an age keypair (public + private key strings) from a mnemonic phrase.
///
/// Derivation chain:
/// 1. Mnemonic → PBKDF2-HMAC-SHA512 seed (BIP-39 standard, empty passphrase)
/// 2. Seed → HKDF-SHA256(salt="fadogen", info="age-identity-v1") → 32 bytes
/// 3. 32 bytes → bech32(hrp="age-secret-key-pq-") → AGE-SECRET-KEY-PQ-1...
/// 4. Parse as a hybrid post-quantum age Identity, whose secret key is that
///    32-byte seed → extract the age1pq1... public key
pub fn derive_keypair_from_mnemonic(mnemonic: &str) -> Result<KeyPair> {
    let parsed: bip39::Mnemonic = mnemonic
        .parse()
        .map_err(|e| IdentityError::Identity(format!("Invalid mnemonic: {e}")))?;

    // BIP-39 seed derivation (PBKDF2-HMAC-SHA512, empty passphrase)
    let seed = parsed.to_seed("");

    // HKDF-SHA256: extract 32 bytes for the age key
    let hk = Hkdf::<Sha256>::new(Some(HKDF_SALT), &seed);
    let mut key_bytes = [0u8; 32];
    hk.expand(HKDF_INFO, &mut key_bytes)
        .map_err(|e| IdentityError::Identity(format!("HKDF expansion failed: {e}")))?;

    // Encode as bech32 with age secret key HRP
    let hrp = Hrp::parse("age-secret-key-pq-")
        .map_err(|e| IdentityError::Identity(format!("Invalid HRP: {e}")))?;
    let secret_key_str = bech32::encode::<Bech32>(hrp, &key_bytes)
        .map_err(|e| IdentityError::Identity(format!("Bech32 encoding failed: {e}")))?;

    // age expects uppercase secret keys
    let secret_key_upper = secret_key_str.to_uppercase();

    // Validate by parsing as an age Identity
    let identity: Identity = secret_key_upper
        .parse()
        .map_err(|_| IdentityError::Identity("Derived key is not a valid age identity".into()))?;

    let public_key = identity.to_public().to_string();

    Ok(KeyPair {
        public_key,
        private_key: secret_key_upper,
    })
}

/// Generates a new identity: mnemonic + derived keypair.
pub fn generate_identity() -> Result<GeneratedIdentity> {
    let mnemonic = generate_mnemonic()?;
    let keypair = derive_keypair_from_mnemonic(&mnemonic)?;

    Ok(GeneratedIdentity {
        public_key: keypair.public_key,
        private_key: keypair.private_key,
        mnemonic,
    })
}

/// A keypair containing both public and private keys as strings.
#[derive(Clone)]
pub struct KeyPair {
    pub public_key: String,
    pub private_key: String,
}

impl std::fmt::Debug for KeyPair {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("KeyPair")
            .field("public_key", &self.public_key)
            .finish_non_exhaustive()
    }
}

/// Saves a private key to the OS keychain, off the async executor so a
/// (potentially prompting) keychain access can't stall the runtime.
pub async fn save_private_key_async(key: &str) -> Result<()> {
    key.parse::<Identity>()
        .map_err(|_| IdentityError::Identity("Invalid age private key".into()))?;

    credentials::set_credential_async(AGE_PRIVATE_KEY, key.to_string()).await?;
    Ok(())
}

/// Restore the previous credential if the prepared database commit fails.
/// The OS keychain cannot participate in a SQLite transaction.
pub(crate) async fn commit_recovery(
    key: &str,
    commit: impl Future<Output = Result<()>>,
) -> Result<()> {
    let previous = credentials::get_credential_async(AGE_PRIVATE_KEY).await?;
    if previous.as_deref() == Some(key) {
        return commit.await;
    }
    save_private_key_async(key).await?;
    if let Err(error) = commit.await {
        if credentials::get_credential_async(AGE_PRIVATE_KEY)
            .await?
            .as_deref()
            == Some(key)
        {
            match previous {
                Some(saved) => credentials::set_credential_async(AGE_PRIVATE_KEY, saved).await?,
                None => credentials::delete_credential_async(AGE_PRIVATE_KEY).await?,
            }
        }
        return Err(error);
    }
    Ok(())
}

/// Retrieves the private key from the OS keychain.
pub fn get_private_key() -> Result<Option<String>> {
    Ok(credentials::get_credential(AGE_PRIVATE_KEY)?)
}

/// Retrieves the private key from the OS keychain, or returns an error if absent.
pub fn require_private_key() -> Result<String> {
    get_private_key()?.ok_or_else(|| IdentityError::Identity("No age key found".into()))
}

/// Checks if a private key exists in the OS keychain.
pub fn has_private_key() -> Result<bool> {
    Ok(credentials::has_credential(AGE_PRIVATE_KEY)?)
}

/// Derives the public key from a private key string.
pub fn derive_public_key(private_key: &str) -> Result<String> {
    let identity: Identity = private_key
        .parse()
        .map_err(|_| IdentityError::Identity("Invalid age private key".into()))?;

    Ok(identity.to_public().to_string())
}

/// Derives a deterministic personal topic ID from a private key.
///
/// Uses HKDF-SHA256 with the private key bytes as IKM to produce
/// a 32-byte topic ID unique to each user's identity.
pub fn derive_personal_topic_id(private_key: &str) -> Result<[u8; 32]> {
    let hk = Hkdf::<Sha256>::new(Some(HKDF_SALT), private_key.as_bytes());
    let mut topic_bytes = [0u8; 32];
    hk.expand(PERSONAL_TOPIC_INFO, &mut topic_bytes)
        .map_err(|e| IdentityError::Identity(format!("HKDF expansion failed: {e}")))?;
    Ok(topic_bytes)
}

/// Derives the 32-byte seed of a member's Ed25519 **signing identity** from the age
/// private key.
///
/// The age key is itself mnemonic-derived, so this signing identity is equally
/// restorable on any device from the recovery phrase, without persisting an extra
/// secret. The HKDF `info` label domain-separates it from the age key and from
/// [`derive_personal_topic_id`], so the three secrets are cryptographically
/// independent even though they share one root.
///
/// This is the per-member authority key of the team control-plane: membership and
/// rotation operations are signed by it (ADR 0006). It
/// signs only, the age key keeps all encryption duties.
pub fn derive_signing_identity_seed(private_key: &str) -> Result<[u8; 32]> {
    // Fail closed on anything that is not a real age identity.
    private_key
        .parse::<Identity>()
        .map_err(|_| IdentityError::Identity("Invalid age private key".into()))?;
    let hk = Hkdf::<Sha256>::new(Some(HKDF_SALT), private_key.as_bytes());
    let mut seed = [0u8; 32];
    hk.expand(SIGNING_IDENTITY_INFO, &mut seed)
        .map_err(|e| IdentityError::Identity(format!("HKDF expansion failed: {e}")))?;
    Ok(seed)
}

/// Generates a random keypair for testing.
#[cfg(test)]
pub fn test_keypair() -> KeyPair {
    let mnemonic = generate_mnemonic().expect("Failed to generate mnemonic");
    derive_keypair_from_mnemonic(&mnemonic).expect("Failed to derive keypair")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_material_stays_out_of_debug_output_and_the_private_key_stays_native() {
        let identity = generate_identity().unwrap();
        let pair = derive_keypair_from_mnemonic(&identity.mnemonic).unwrap();
        let debug = format!("{identity:?} {pair:#?}");
        assert!(!debug.contains(&identity.private_key));
        assert!(!debug.contains(&identity.mnemonic));
        let serialized = serde_json::to_string(&identity).unwrap();
        assert!(!serialized.contains(&identity.private_key));
        assert!(serialized.contains(&identity.mnemonic));
    }

    #[test]
    fn test_generate_mnemonic_produces_12_words() {
        let mnemonic = generate_mnemonic().unwrap();
        let words: Vec<&str> = mnemonic.split_whitespace().collect();
        assert_eq!(words.len(), 12);
    }

    #[test]
    fn test_derive_keypair_deterministic() {
        let mnemonic = generate_mnemonic().unwrap();
        let kp1 = derive_keypair_from_mnemonic(&mnemonic).unwrap();
        let kp2 = derive_keypair_from_mnemonic(&mnemonic).unwrap();

        assert_eq!(kp1.public_key, kp2.public_key);
        assert_eq!(kp1.private_key, kp2.private_key);
    }

    #[test]
    fn test_derive_keypair_produces_valid_age_keys() {
        let mnemonic = generate_mnemonic().unwrap();
        let kp = derive_keypair_from_mnemonic(&mnemonic).unwrap();

        assert!(kp.public_key.starts_with("age1pq1"));
        assert!(kp.private_key.starts_with("AGE-SECRET-KEY-PQ-1"));
    }

    #[test]
    fn test_derive_keypair_roundtrip_public_key() {
        let mnemonic = generate_mnemonic().unwrap();
        let kp = derive_keypair_from_mnemonic(&mnemonic).unwrap();

        let derived_pub = derive_public_key(&kp.private_key).unwrap();
        assert_eq!(derived_pub, kp.public_key);
    }

    #[test]
    fn test_derive_keypair_invalid_mnemonic() {
        let result = derive_keypair_from_mnemonic("invalid mnemonic");
        assert!(result.is_err());
    }

    #[test]
    fn test_different_mnemonics_produce_different_keys() {
        let m1 = generate_mnemonic().unwrap();
        let m2 = generate_mnemonic().unwrap();

        let kp1 = derive_keypair_from_mnemonic(&m1).unwrap();
        let kp2 = derive_keypair_from_mnemonic(&m2).unwrap();

        assert_ne!(kp1.public_key, kp2.public_key);
        assert_ne!(kp1.private_key, kp2.private_key);
    }

    #[test]
    fn test_generate_identity() {
        let identity = generate_identity().unwrap();

        assert!(identity.public_key.starts_with("age1pq1"));
        assert_eq!(identity.mnemonic.split_whitespace().count(), 12);

        // Verify mnemonic derives back to the same public key
        let kp = derive_keypair_from_mnemonic(&identity.mnemonic).unwrap();
        assert_eq!(kp.public_key, identity.public_key);
    }

    #[test]
    fn test_derive_personal_topic_id_deterministic() {
        let kp = test_keypair();
        let t1 = derive_personal_topic_id(&kp.private_key).unwrap();
        let t2 = derive_personal_topic_id(&kp.private_key).unwrap();
        assert_eq!(t1, t2);
    }

    #[test]
    fn test_derive_personal_topic_id_different_keys() {
        let kp1 = test_keypair();
        let kp2 = test_keypair();
        let t1 = derive_personal_topic_id(&kp1.private_key).unwrap();
        let t2 = derive_personal_topic_id(&kp2.private_key).unwrap();
        assert_ne!(t1, t2);
    }

    #[test]
    fn signing_identity_seed_is_deterministic_and_restorable() {
        let mnemonic = generate_mnemonic().unwrap();
        let kp = derive_keypair_from_mnemonic(&mnemonic).unwrap();
        let s1 = derive_signing_identity_seed(&kp.private_key).unwrap();
        let s2 = derive_signing_identity_seed(&kp.private_key).unwrap();
        assert_eq!(s1, s2, "same key → same identity seed");
        // Restorable: re-deriving the age key from the SAME mnemonic (a new device)
        // yields the same signing identity.
        let kp_again = derive_keypair_from_mnemonic(&mnemonic).unwrap();
        let s3 = derive_signing_identity_seed(&kp_again.private_key).unwrap();
        assert_eq!(s1, s3, "restorable from the recovery phrase on any device");
    }

    #[test]
    fn signing_identity_seed_differs_per_key() {
        let k1 = test_keypair();
        let k2 = test_keypair();
        assert_ne!(
            derive_signing_identity_seed(&k1.private_key).unwrap(),
            derive_signing_identity_seed(&k2.private_key).unwrap()
        );
    }

    #[test]
    fn signing_identity_seed_is_domain_separated_from_topic_id() {
        // One root key, distinct HKDF labels → independent secrets.
        let kp = test_keypair();
        let seed = derive_signing_identity_seed(&kp.private_key).unwrap();
        let topic = derive_personal_topic_id(&kp.private_key).unwrap();
        assert_ne!(
            seed, topic,
            "the signing identity must not collide with the personal topic id"
        );
    }

    #[test]
    fn signing_identity_seed_rejects_invalid_key() {
        assert!(derive_signing_identity_seed("not-an-age-key").is_err());
    }

    #[test]
    fn test_known_mnemonic_determinism() {
        // A fixed valid BIP-39 mnemonic for determinism testing
        let mnemonic = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
        let kp1 = derive_keypair_from_mnemonic(mnemonic).unwrap();
        let kp2 = derive_keypair_from_mnemonic(mnemonic).unwrap();

        assert_eq!(kp1.public_key, kp2.public_key);
        assert_eq!(kp1.private_key, kp2.private_key);
        assert!(kp1.public_key.starts_with("age1pq1"));
        assert!(kp1.private_key.starts_with("AGE-SECRET-KEY-PQ-1"));
    }
}
