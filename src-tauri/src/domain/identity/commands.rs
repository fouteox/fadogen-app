//! Tauri commands for age identity management.

use super::service::{self, GeneratedIdentity};
use crate::error::Result;

/// Generates a new identity (mnemonic + derived age keypair).
///
/// Returns the public key and mnemonic phrase (private key is saved to keychain).
#[tauri::command]
pub fn generate_age_key() -> Result<GeneratedIdentity> {
    let identity = service::generate_identity()?;
    service::save_private_key(&identity.private_key)?;

    log::info!("[Identity] Generated and saved new age keypair from mnemonic");
    Ok(identity)
}

/// Imports an identity from a BIP-39 mnemonic phrase.
///
/// Derives the age keypair, saves the private key to the keychain,
/// and returns the public key.
#[tauri::command]
pub fn import_from_mnemonic(mnemonic: String) -> Result<String> {
    let keypair = service::derive_keypair_from_mnemonic(&mnemonic)?;
    service::save_private_key(&keypair.private_key)?;

    log::info!("[Identity] Imported age keypair from mnemonic");
    Ok(keypair.public_key)
}

/// Checks if an age private key exists in the keychain.
#[tauri::command]
pub fn has_age_key() -> Result<bool> {
    service::has_private_key()
}

/// Retrieves the public key for the stored age identity.
///
/// Returns None if no private key is stored.
#[tauri::command]
pub fn get_age_public_key() -> Result<Option<String>> {
    match service::get_private_key()? {
        Some(pk) => Ok(Some(service::derive_public_key(&pk)?)),
        None => Ok(None),
    }
}
