//! Tauri commands for age identity management.

use crate::AppState;
use crate::domain::identity::service::{self, GeneratedIdentity};
use crate::error::Result;
use crate::shared::event_emitter::EventEmitter;
use tauri::State;

async fn reconnect_sync(emitter: &EventEmitter, state: &AppState, secret_key: &str) {
    if let Some(sync) = state.sync.read().await.as_ref()
        && let Err(e) = sync
            .reconnect_personal_topic(emitter, &state.db, secret_key)
            .await
    {
        log::warn!("[Identity] Failed to reconnect personal topic: {}", e);
    }
}

/// Generates a new identity (mnemonic + derived age keypair).
///
/// Returns the public key and mnemonic phrase (private key is saved to keychain).
/// Sets personal_blob_version to 1 (this is the first device on the account),
/// then reconnects the personal gossip topic so sync uses the new key immediately.
#[tauri::command]
#[specta::specta]
pub async fn generate_age_key(state: State<'_, AppState>) -> Result<GeneratedIdentity> {
    let _guard = crate::domain::blob::recovery::begin(&state.db).await?;
    state.recovery.clear();
    if crate::domain::settings::repository::get_settings(&state.db)
        .await?
        .onboarding_completed
        && crate::domain::blob::service::has_user_blob(&state.db).await?
    {
        return Err(crate::domain::identity::error::IdentityError::Identity(
            "Cannot replace an existing profile during account creation".into(),
        )
        .into());
    }
    let identity = service::generate_identity()?;
    service::save_private_key_async(&identity.private_key).await?;

    // Account creation: version starts at 1, this device is the first device on this account.
    if let Err(e) =
        crate::domain::settings::repository::set_personal_blob_version(&state.db, 1).await
    {
        log::warn!(
            "[Identity] Failed to initialize personal blob version: {}",
            e
        );
    }

    reconnect_sync(&state.emitter, &state, &identity.private_key).await;
    log::info!("[Identity] Generated and saved new age keypair from mnemonic");
    Ok(identity)
}

/// Stages a recovery key for the following backup import without changing the saved identity.
#[tauri::command]
#[specta::specta]
pub async fn import_from_mnemonic(mnemonic: String, state: State<'_, AppState>) -> Result<String> {
    state.recovery.clear();
    let keypair = service::derive_keypair_from_mnemonic(&mnemonic)?;
    state.recovery.stage(keypair.private_key);
    Ok(keypair.public_key)
}

/// Checks if an age private key exists in the keychain.
#[tauri::command]
#[specta::specta]
pub fn has_age_key() -> Result<bool> {
    Ok(service::has_private_key()?)
}

/// Retrieves the public key for the stored age identity.
///
/// Returns None if no private key is stored.
#[tauri::command]
#[specta::specta]
pub fn get_age_public_key() -> Result<Option<String>> {
    match service::get_private_key()? {
        Some(pk) => Ok(Some(service::derive_public_key(&pk)?)),
        None => Ok(None),
    }
}
