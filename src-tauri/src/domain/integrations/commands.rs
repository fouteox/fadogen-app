//! Tauri commands for credential management.

use super::credentials;
use crate::error::Result;

/// Stores a credential securely in the OS keychain.
#[tauri::command]
pub fn save_credential(key: String, value: String) -> Result<()> {
    credentials::set_credential(&key, &value)
}

/// Retrieves a credential from the OS keychain.
/// Returns None if the credential doesn't exist.
#[tauri::command]
pub fn get_credential(key: String) -> Result<Option<String>> {
    credentials::get_credential(&key)
}

/// Checks if a credential exists (without revealing its value).
#[tauri::command]
pub fn has_credential(key: String) -> Result<bool> {
    credentials::has_credential(&key)
}

/// Deletes a credential from the OS keychain.
#[tauri::command]
pub fn delete_credential(key: String) -> Result<()> {
    credentials::delete_credential(&key)
}
