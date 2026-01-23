//! Secure credential storage via OS keychain.
//!
//! Uses the `keyring` crate which provides:
//! - macOS: Keychain
//! - Windows: Credential Manager
//! - Linux: Secret Service (GNOME Keyring, KWallet)

use crate::error::{AppError, Result};

const SERVICE_NAME: &str = "dev.fadogen.spin";

/// Stores a credential in the OS keychain.
pub fn set_credential(key: &str, value: &str) -> Result<()> {
    let entry = keyring::Entry::new(SERVICE_NAME, key)
        .map_err(|e| AppError::Keyring(e.to_string()))?;

    entry
        .set_password(value)
        .map_err(|e| AppError::Keyring(e.to_string()))?;

    log::info!("[Keyring] Stored credential for key: {} (length: {})", key, value.len());
    Ok(())
}

/// Retrieves a credential from the OS keychain.
/// Returns None if the credential doesn't exist.
pub fn get_credential(key: &str) -> Result<Option<String>> {
    let entry = keyring::Entry::new(SERVICE_NAME, key)
        .map_err(|e| AppError::Keyring(e.to_string()))?;

    match entry.get_password() {
        Ok(password) => Ok(Some(password)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(AppError::Keyring(e.to_string())),
    }
}

/// Deletes a credential from the OS keychain.
pub fn delete_credential(key: &str) -> Result<()> {
    let entry = keyring::Entry::new(SERVICE_NAME, key)
        .map_err(|e| AppError::Keyring(e.to_string()))?;

    match entry.delete_credential() {
        Ok(()) => {
            log::debug!("[Keyring] Deleted credential for key: {}", key);
            Ok(())
        }
        Err(keyring::Error::NoEntry) => Ok(()), // Already deleted
        Err(e) => Err(AppError::Keyring(e.to_string())),
    }
}

/// Checks if a credential exists in the OS keychain.
pub fn has_credential(key: &str) -> Result<bool> {
    get_credential(key).map(|opt| opt.is_some())
}
