//! Secure credential storage via OS keychain.
//!
//! All secrets are consolidated in a **single** keychain entry (JSON map)
//! so the OS prompts for access at most once per session.
//!
//! Uses the `keyring` crate which provides:
//! - macOS: Keychain
//! - Windows: Credential Manager  (limit ≈ 2 560 bytes; our payload is ~500 bytes)
//! - Linux: Secret Service (GNOME Keyring, KWallet)

use std::collections::HashMap;

use parking_lot::RwLock;

use super::error::{InfraError, Result};
use super::paths;

/// In-memory cache: loaded once from the keychain, written back on mutation.
static CACHE: RwLock<Option<HashMap<String, String>>> = RwLock::new(None);

/// Builds the unique keyring entry shared by all credentials.
fn keyring_entry() -> Result<keyring::Entry> {
    let service = paths::app_identifier()?;
    Ok(keyring::Entry::new(service, "credentials")?)
}

/// Loads the JSON map from the keychain into `CACHE` (no-op if already loaded).
fn ensure_loaded() -> Result<()> {
    // Fast path: already cached.
    {
        let guard = CACHE.read();
        if guard.is_some() {
            return Ok(());
        }
    }

    // Slow path: first access — read from keychain.
    let mut guard = CACHE.write();
    // Double-check after acquiring write lock.
    if guard.is_some() {
        return Ok(());
    }

    let entry = keyring_entry()?;
    let map = match entry.get_password() {
        Ok(json) => serde_json::from_str(&json)
            .map_err(|e| InfraError::Keyring(format!("Corrupted credential store: {e}")))?,
        Err(keyring::Error::NoEntry) => HashMap::new(),
        Err(e) => return Err(e.into()),
    };

    log::debug!("[Keyring] Loaded credential store ({} keys)", map.len());
    *guard = Some(map);
    Ok(())
}

/// Serializes the in-memory map back to the keychain.
fn flush(map: &HashMap<String, String>) -> Result<()> {
    let entry = keyring_entry()?;
    if map.is_empty() {
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => {}
            Err(e) => return Err(e.into()),
        }
    } else {
        let json = serde_json::to_string(map).expect("HashMap<String,String> always serializes");
        entry.set_password(&json)?;
    }
    Ok(())
}

/// Stores a credential in the OS keychain.
pub fn set_credential(key: &str, value: &str) -> Result<()> {
    ensure_loaded()?;

    let mut guard = CACHE.write();
    let map = guard.as_mut().expect("cache loaded by ensure_loaded");

    if map.get(key).is_none_or(|v| v != value) {
        let prev = map.insert(key.to_owned(), value.to_owned());
        if let Err(e) = flush(map) {
            // Revert to keep cache consistent with keychain.
            match prev {
                Some(old) => {
                    map.insert(key.to_owned(), old);
                }
                None => {
                    map.remove(key);
                }
            }
            return Err(e);
        }
        log::debug!(
            "[Keyring] Stored credential for key: {} (length: {})",
            key,
            value.len()
        );
    }

    Ok(())
}

/// Retrieves a credential from the OS keychain.
/// Returns None if the credential doesn't exist.
pub fn get_credential(key: &str) -> Result<Option<String>> {
    ensure_loaded()?;

    let guard = CACHE.read();
    let map = guard.as_ref().expect("cache loaded by ensure_loaded");
    Ok(map.get(key).cloned())
}

/// Deletes a credential from the OS keychain.
/// Returns Ok(()) even if the credential didn't exist.
pub fn delete_credential(key: &str) -> Result<()> {
    ensure_loaded()?;

    let mut guard = CACHE.write();
    let map = guard.as_mut().expect("cache loaded by ensure_loaded");

    if let Some(old) = map.remove(key) {
        if let Err(e) = flush(map) {
            map.insert(key.to_owned(), old);
            return Err(e);
        }
    }

    Ok(())
}

/// Checks if a credential exists in the OS keychain.
pub fn has_credential(key: &str) -> Result<bool> {
    get_credential(key).map(|opt| opt.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Once;

    static TEST_LOCK: parking_lot::Mutex<()> = parking_lot::Mutex::new(());
    static INIT: Once = Once::new();

    /// Initializes mock keyring + test app identifier (once), then resets cache.
    fn setup() -> parking_lot::MutexGuard<'static, ()> {
        INIT.call_once(|| {
            let _ = keyring::set_default_credential_builder(
                keyring::mock::default_credential_builder(),
            );
            crate::paths::init_test_identifier();
        });
        let guard = TEST_LOCK.lock();
        *CACHE.write() = None;
        guard
    }

    #[test]
    fn set_and_get_roundtrip() {
        let _lock = setup();
        set_credential("rtrip_key", "rtrip_val").unwrap();
        assert_eq!(
            get_credential("rtrip_key").unwrap(),
            Some("rtrip_val".into())
        );
    }

    #[test]
    fn get_missing_key_returns_none() {
        let _lock = setup();
        assert_eq!(get_credential("nonexistent").unwrap(), None);
    }

    #[test]
    fn has_credential_reports_correctly() {
        let _lock = setup();
        set_credential("exists", "yes").unwrap();
        assert!(has_credential("exists").unwrap());
        assert!(!has_credential("nope").unwrap());
    }

    #[test]
    fn delete_removes_key() {
        let _lock = setup();
        set_credential("to_delete", "val").unwrap();
        delete_credential("to_delete").unwrap();
        assert_eq!(get_credential("to_delete").unwrap(), None);
    }

    #[test]
    fn delete_nonexistent_is_ok() {
        let _lock = setup();
        delete_credential("never_existed").unwrap();
    }

    #[test]
    fn set_same_value_is_idempotent() {
        let _lock = setup();
        set_credential("idem", "val").unwrap();
        set_credential("idem", "val").unwrap();
        assert_eq!(get_credential("idem").unwrap(), Some("val".into()));
    }
}
