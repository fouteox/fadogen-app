//! Secure credential storage via OS keychain.
//!
//! All secrets are consolidated in a **single** keychain entry (JSON map)
//! so the OS prompts for access at most once per session.
//!
//! ## Backends
//!
//! - **macOS** — `apple-native-keyring-store` with the `keychain` (login)
//!   module. The `protected` module is intentionally *not* used: Fadogen is
//!   distributed as a notarized DMG signed with a Developer ID certificate,
//!   not through the Mac App Store with a provisioning profile, so the
//!   protected-data store's entitlement requirements don't apply.
//! - **Windows** — `windows-native-keyring-store` (Windows Credential
//!   Manager).
//! - **Linux** — `dbus-secret-service-keyring-store` with the `crypto-rust`
//!   feature, so the Secret Service session encryption is pure Rust and the
//!   build doesn't need OpenSSL system headers, matching the rest of the
//!   project's pure-Rust crypto stack.
//!
//! ## Lifecycle
//!
//! [`init`] must be called once at application startup (from
//! `app/bootstrap.rs::setup`) before any credential is read or written. It
//! builds the platform store and installs it as `keyring-core`'s default,
//! propagating any platform error so startup aborts with a diagnosable
//! message rather than panicking later inside a command handler.
//!
//! The [`STORE_INSTALLED`] guard ensures the underlying
//! `keyring_core::set_default_store` runs at most once per process. Tests
//! claim the same slot with `keyring_core::mock::Store`, so any subsequent
//! production call to [`init`] becomes a no-op and the mock stays in place.

use std::collections::HashMap;
use std::sync::OnceLock;

use parking_lot::RwLock;

use super::error::{InfraError, Result};
use super::paths;

/// In-memory cache: loaded once from the keychain, written back on mutation.
static CACHE: RwLock<Option<HashMap<String, String>>> = RwLock::new(None);

/// Guards `keyring_core::set_default_store` so a single store is installed
/// per process. Production code claims the slot through [`init`]; tests claim
/// it with a mock from their `setup` helper.
static STORE_INSTALLED: OnceLock<()> = OnceLock::new();

/// Installs the platform-native credential store as `keyring-core`'s default.
///
/// Call exactly once during application startup, before any credential
/// access. Errors propagate out via [`InfraError::Keyring`] so the caller
/// (typically `app/bootstrap.rs::setup`) can surface them to the user.
pub fn init() -> Result<()> {
    // Someone already claimed the slot: a second startup call, or a test
    // mock. Returning here is what makes this the documented no-op. Building
    // the platform store first would only produce a value to drop, and on
    // Linux building one opens a Secret Service session over DBus, which
    // fails outright wherever no Secret Service runs.
    if STORE_INSTALLED.get().is_some() {
        return Ok(());
    }

    #[cfg(target_os = "macos")]
    let store = apple_native_keyring_store::keychain::Store::new()?;
    #[cfg(target_os = "windows")]
    let store = windows_native_keyring_store::Store::new()?;
    #[cfg(target_os = "linux")]
    let store = dbus_secret_service_keyring_store::store::Store::new()?;

    // Two concurrent first calls both reach here; `get_or_init` picks one and
    // drops the loser's store at end of scope. Either way the post-condition
    // "a store is installed" holds.
    STORE_INSTALLED.get_or_init(|| {
        keyring_core::set_default_store(store);
    });
    Ok(())
}

/// Builds the unique keyring entry shared by all credentials.
fn keyring_entry() -> Result<keyring_core::Entry> {
    let service = paths::app_identifier()?;
    Ok(keyring_core::Entry::new(service, "credentials")?)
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
        Err(keyring_core::Error::NoEntry) => HashMap::new(),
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
            Ok(()) | Err(keyring_core::Error::NoEntry) => {}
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

    if let Some(old) = map.remove(key)
        && let Err(e) = flush(map)
    {
        map.insert(key.to_owned(), old);
        return Err(e);
    }

    Ok(())
}

/// Checks if a credential exists in the OS keychain.
pub fn has_credential(key: &str) -> Result<bool> {
    get_credential(key).map(|opt| opt.is_some())
}

// ============================================================================
// ASYNC FAÇADE
// ============================================================================
//
// OS keychain access can block: a macOS access prompt, Linux Secret Service IPC,
// or the one-time decryption of the credential store. These wrappers run the
// sync operations on the blocking thread pool so they never stall an async
// runtime worker. All keychain keys are `&'static str` constants, so they cross
// the spawn_blocking boundary freely.

/// Runs a blocking keychain operation off the async runtime's worker threads.
async fn run_blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| InfraError::Keyring(format!("Keychain task panicked: {e}")))?
}

/// Async wrapper over [`get_credential`].
pub async fn get_credential_async(key: &'static str) -> Result<Option<String>> {
    run_blocking(move || get_credential(key)).await
}

/// Async wrapper over [`set_credential`].
pub async fn set_credential_async(key: &'static str, value: String) -> Result<()> {
    run_blocking(move || set_credential(key, &value)).await
}

/// Async wrapper over [`delete_credential`].
pub async fn delete_credential_async(key: &'static str) -> Result<()> {
    run_blocking(move || delete_credential(key)).await
}

/// Async wrapper over [`has_credential`].
pub async fn has_credential_async(key: &'static str) -> Result<bool> {
    run_blocking(move || has_credential(key)).await
}

/// Test-only helpers shared between unit-test modules so that any test that
/// touches the keychain can install the mock store and serialize against
/// concurrent users of `CACHE`.
#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use std::sync::Once;

    static TEST_LOCK: parking_lot::Mutex<()> = parking_lot::Mutex::new(());
    static INIT: Once = Once::new();

    /// Claims `STORE_INSTALLED` with `keyring_core::mock::Store`, installs the
    /// test app identifier (once per process), and resets the in-memory
    /// `CACHE`. Returns a guard that serializes the test against other
    /// keychain-touching tests so they don't observe each other's mutations.
    ///
    /// Once the mock claims the OnceLock, any subsequent production
    /// [`init`] call becomes a no-op, so test bootstrapping that exercises
    /// real code paths still resolves against the mock.
    pub(crate) fn setup_mock_keychain() -> parking_lot::MutexGuard<'static, ()> {
        INIT.call_once(|| {
            STORE_INSTALLED.get_or_init(|| {
                keyring_core::set_default_store(
                    keyring_core::mock::Store::new().expect("Failed to init mock store"),
                );
            });
            crate::paths::init_test_identifier();
        });
        let guard = TEST_LOCK.lock();
        *CACHE.write() = None;
        guard
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::setup_mock_keychain as setup;
    use super::*;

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

    #[test]
    fn init_after_mock_is_noop() {
        let _lock = setup();
        // Production init returns on the claimed OnceLock without building a
        // platform store, so the mock stays in place and a subsequent
        // credential write succeeds without ever touching the OS keychain.
        // On a Linux runner with no Secret Service, building that store is
        // also what would fail, which is how this test caught the missing
        // early return.
        super::init().expect("init must be a no-op after the mock is installed");
        set_credential("post_init", "val").unwrap();
        assert_eq!(get_credential("post_init").unwrap(), Some("val".into()));
    }
}
