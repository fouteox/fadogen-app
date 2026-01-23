//! Tauri commands for age identity management.

use super::service::{self, KeyPair};
use crate::error::Result;

/// Generates a new age keypair and saves the private key to the keychain.
///
/// Returns the complete keypair (public and private keys).
#[tauri::command]
pub fn generate_age_key() -> Result<KeyPair> {
    let keypair = service::generate_keypair();
    service::save_private_key(&keypair.private_key)?;

    log::info!("[Identity] Generated and saved new age keypair");
    Ok(keypair)
}

/// Imports an existing age private key into the keychain.
///
/// Validates the key format and returns the derived public key.
#[tauri::command]
pub fn import_age_key(private_key: String) -> Result<String> {
    // Log start with masked key (first 20 chars only)
    let masked_key = if private_key.len() > 20 {
        format!("{}...", &private_key[..20])
    } else {
        "[too short]".to_string()
    };
    log::info!("[Identity] Importing age key: {}", masked_key);

    // Validate and derive public key first (fails fast if invalid)
    let public_key = match service::derive_public_key(&private_key) {
        Ok(pk) => {
            log::info!(
                "[Identity] Private key validated, derived public key: {}",
                pk
            );
            pk
        }
        Err(e) => {
            log::error!("[Identity] Private key validation FAILED: {}", e);
            return Err(e);
        }
    };

    // Save to keychain
    match service::save_private_key(&private_key) {
        Ok(()) => {
            log::info!("[Identity] Key saved to keychain successfully");
        }
        Err(e) => {
            log::error!("[Identity] Failed to save key to keychain: {}", e);
            return Err(e);
        }
    }

    log::info!("[Identity] Age key import completed successfully");
    Ok(public_key)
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
