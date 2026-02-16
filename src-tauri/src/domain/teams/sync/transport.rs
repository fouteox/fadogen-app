//! iroh Endpoint + Router + Gossip setup.

use iroh::protocol::Router;
use iroh::{Endpoint, SecretKey};
use iroh_gossip::net::Gossip;
use iroh_gossip::ALPN;
use tauri::AppHandle;

use super::super::invite::{self, InviteHandler};
use crate::error::{AppError, Result};

const KEYRING_SERVICE: &str = "app.spin.iroh";
const KEYRING_USER: &str = "iroh_secret_key";

/// Gets or creates the iroh Ed25519 secret key from the OS keychain.
pub fn get_or_create_secret_key() -> Result<SecretKey> {
    let entry = keyring::Entry::new(KEYRING_SERVICE, KEYRING_USER)
        .map_err(|e| AppError::Keyring(format!("Failed to access keyring: {}", e)))?;

    match entry.get_password() {
        Ok(hex_str) => {
            let bytes = hex::decode(&hex_str)
                .map_err(|e| AppError::Sync(format!("Invalid stored key: {}", e)))?;
            let bytes: [u8; 32] = bytes
                .try_into()
                .map_err(|_| AppError::Sync("Stored key must be 32 bytes".into()))?;
            Ok(SecretKey::from_bytes(&bytes))
        }
        Err(keyring::Error::NoEntry) => {
            let mut bytes = [0u8; 32];
            getrandom::fill(&mut bytes)
                .map_err(|e| AppError::Sync(format!("RNG failed: {}", e)))?;
            let key = SecretKey::from_bytes(&bytes);
            let hex_str = hex::encode(key.to_bytes());
            entry
                .set_password(&hex_str)
                .map_err(|e| AppError::Keyring(format!("Failed to store key: {}", e)))?;
            log::info!("[Sync] Generated new iroh secret key");
            Ok(key)
        }
        Err(e) => Err(AppError::Keyring(format!("Keyring read failed: {}", e))),
    }
}

/// Spawns the iroh transport layer (Endpoint + Gossip + Router + InviteHandler).
pub async fn spawn_transport(
    secret_key: SecretKey,
    app: AppHandle,
) -> Result<(Endpoint, Gossip, Router, InviteHandler)> {
    let endpoint = Endpoint::builder()
        .secret_key(secret_key)
        .bind()
        .await
        .map_err(|e| AppError::Sync(format!("Failed to bind endpoint: {}", e)))?;

    let gossip = Gossip::builder().spawn(endpoint.clone());
    let invite_handler = InviteHandler::new(app);

    let router = Router::builder(endpoint.clone())
        .accept(ALPN, gossip.clone())
        .accept(invite::INVITE_ALPN, invite_handler.clone())
        .spawn();

    log::info!("[Sync] Transport started, EndpointId: {}", endpoint.id());

    Ok((endpoint, gossip, router, invite_handler))
}
