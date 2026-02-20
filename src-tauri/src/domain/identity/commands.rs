//! Tauri commands for age identity management.

use super::service::{self, GeneratedIdentity};
use crate::error::Result;
use crate::AppState;
use tauri::{AppHandle, State};

async fn reconnect_sync(app: &AppHandle, state: &AppState, secret_key: &str) {
    if let Some(sync) = state.sync.read().await.as_ref() {
        if let Err(e) = sync
            .reconnect_personal_topic(app, &state.db, secret_key)
            .await
        {
            log::warn!("[Identity] Failed to reconnect personal topic: {}", e);
        }
    }
}

/// Generates a new identity (mnemonic + derived age keypair).
///
/// Returns the public key and mnemonic phrase (private key is saved to keychain).
/// Sets personal_blob_version to 1 (this is the first device on the account),
/// then reconnects the personal gossip topic so sync uses the new key immediately.
#[tauri::command]
pub async fn generate_age_key(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<GeneratedIdentity> {
    let identity = service::generate_identity()?;
    service::save_private_key(&identity.private_key)?;

    // Account creation: version starts at 1 — this device is the first device on this account.
    if let Err(e) = crate::domain::settings::repository::set_setting(
        &state.db,
        crate::shared::constants::settings::PERSONAL_BLOB_VERSION,
        "1",
    )
    .await
    {
        log::warn!(
            "[Identity] Failed to initialize personal blob version: {}",
            e
        );
    }

    reconnect_sync(&app, &state, &identity.private_key).await;
    log::info!("[Identity] Generated and saved new age keypair from mnemonic");
    Ok(identity)
}

/// Imports an identity from a BIP-39 mnemonic phrase.
///
/// Derives the age keypair, saves the private key to the keychain,
/// and reconnects the personal gossip topic so sync uses the new key immediately.
#[tauri::command]
pub async fn import_from_mnemonic(
    mnemonic: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<String> {
    let keypair = service::derive_keypair_from_mnemonic(&mnemonic)?;
    service::save_private_key(&keypair.private_key)?;
    reconnect_sync(&app, &state, &keypair.private_key).await;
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
