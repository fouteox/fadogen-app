//! Secure credential storage via OS keychain.
//!
//! Uses the `keyring` crate which provides:
//! - macOS: Keychain
//! - Windows: Credential Manager
//! - Linux: Secret Service (GNOME Keyring, KWallet)

use crate::error::Result;
use crate::paths;

fn keyring_entry(key: &str) -> Result<keyring::Entry> {
    let service = paths::app_identifier()?;
    Ok(keyring::Entry::new(service, key)?)
}

/// Stores a credential in the OS keychain.
pub fn set_credential(key: &str, value: &str) -> Result<()> {
    let entry = keyring_entry(key)?;

    entry.set_password(value)?;

    log::info!("[Keyring] Stored credential for key: {} (length: {})", key, value.len());
    Ok(())
}

/// Retrieves a credential from the OS keychain.
/// Returns None if the credential doesn't exist.
pub fn get_credential(key: &str) -> Result<Option<String>> {
    let entry = keyring_entry(key)?;

    match entry.get_password() {
        Ok(password) => Ok(Some(password)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// Deletes a credential from the OS keychain.
pub fn delete_credential(key: &str) -> Result<()> {
    let entry = keyring_entry(key)?;

    match entry.delete_credential() {
        Ok(()) => {
            log::debug!("[Keyring] Deleted credential for key: {}", key);
            Ok(())
        }
        Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(e.into()),
    }
}

/// Checks if a credential exists in the OS keychain.
pub fn has_credential(key: &str) -> Result<bool> {
    get_credential(key).map(|opt| opt.is_some())
}
