//! Personal topic for cross-device team list synchronization.
//!
//! Each user has a unique gossip topic derived from their AGE private key.
//! All their devices subscribe to this topic and broadcast/receive the list
//! of teams so a new device can auto-discover existing teams.

use std::collections::HashMap;
use std::sync::Arc;

use futures_lite::StreamExt;
use iroh_gossip::api::GossipReceiver;
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use tauri::{AppHandle, Emitter};
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;

use super::peers::PersonalPeerRepository;
use super::state::TeamTopicHandle;
use crate::domain::teams::{crypto, repository::TeamRepository};
use crate::error::{AppError, Result};
use crate::shared::constants::events;

/// Shared gossip resources needed for team subscription from the personal listener.
pub struct GossipResources {
    pub gossip: iroh_gossip::net::Gossip,
    pub topics: Arc<RwLock<HashMap<String, TeamTopicHandle>>>,
    pub blob_versions: Arc<RwLock<HashMap<String, u64>>>,
    pub parent_cancel: CancellationToken,
}

/// A team entry in the personal blob payload.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersonalTeamEntry {
    pub team_id: String,
    pub topic_id: String,
    pub trusted_verifying_key: String,
}

/// Payload broadcast over the personal gossip topic.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersonalBlobPayload {
    pub version: u64,
    pub teams: Vec<PersonalTeamEntry>,
    pub device_node_ids: Vec<String>,
}

/// All context needed to run the personal gossip listener.
pub struct PersonalListenerContext {
    pub app: AppHandle,
    pub pool: SqlitePool,
    pub secret_key: String,
    pub receiver: GossipReceiver,
    pub cancel: CancellationToken,
    pub personal_version: Arc<RwLock<u64>>,
    pub known_device_ids: Arc<RwLock<Vec<String>>>,
    pub gossip_resources: GossipResources,
}

/// Borrowed references shared by personal event handlers within the listener task.
struct PersonalHandlerCtx<'a> {
    app: &'a AppHandle,
    pool: &'a SqlitePool,
    secret_key: &'a str,
    personal_version: &'a Arc<RwLock<u64>>,
    known_device_ids: &'a Arc<RwLock<Vec<String>>>,
    gossip_resources: &'a GossipResources,
}

/// Encrypts a personal blob payload for the given AGE public key.
pub fn encrypt_personal_blob(payload: &PersonalBlobPayload, public_key: &str) -> Result<String> {
    let json = serde_json::to_vec(payload)
        .map_err(|e| AppError::Sync(format!("Failed to serialize personal blob: {e}")))?;
    let encrypted = crypto::encrypt_for_recipients(&json, &[public_key])?;
    Ok(base64::Engine::encode(
        &base64::engine::general_purpose::STANDARD,
        &encrypted,
    ))
}

/// Decrypts a personal blob payload with the given AGE private key.
pub fn decrypt_personal_blob(encrypted_b64: &str, private_key: &str) -> Result<PersonalBlobPayload> {
    let encrypted = base64::Engine::decode(
        &base64::engine::general_purpose::STANDARD,
        encrypted_b64,
    )
    .map_err(|e| AppError::Sync(format!("Invalid personal blob base64: {e}")))?;

    let decrypted = crypto::decrypt(&encrypted, private_key)?;

    serde_json::from_slice(&decrypted)
        .map_err(|e| AppError::Sync(format!("Failed to parse personal blob: {e}")))
}

/// Builds the personal payload from the current DB state.
pub async fn build_personal_payload(
    pool: &SqlitePool,
    secret_key: &str,
    own_node_id: &str,
    version: u64,
    known_device_ids: &[String],
) -> Result<PersonalBlobPayload> {
    let service = crate::domain::teams::service::TeamService::with_key(
        pool.clone(),
        secret_key.to_string(),
    );
    let teams_info = service.get_all_with_topic().await?;

    let team_repo = TeamRepository::new(pool.clone());
    let mut entries = Vec::with_capacity(teams_info.len());
    for t in teams_info {
        let trusted_verifying_key = team_repo
            .get_trusted_verifying_key(&t.team_id)
            .await
            .ok()
            .flatten()
            .unwrap_or_default();

        entries.push(PersonalTeamEntry {
            team_id: t.team_id,
            topic_id: t.topic_id,
            trusted_verifying_key,
        });
    }

    let mut device_ids: Vec<String> = known_device_ids.to_vec();
    if !device_ids.contains(&own_node_id.to_string()) {
        device_ids.push(own_node_id.to_string());
    }

    Ok(PersonalBlobPayload {
        version,
        teams: entries,
        device_node_ids: device_ids,
    })
}

/// Spawns the personal topic listener task.
pub fn spawn_personal_listener(ctx: PersonalListenerContext) {
    let PersonalListenerContext {
        app,
        pool,
        secret_key,
        mut receiver,
        cancel,
        personal_version,
        known_device_ids,
        gossip_resources,
    } = ctx;

    tokio::spawn(async move {
        let hctx = PersonalHandlerCtx {
            app: &app,
            pool: &pool,
            secret_key: &secret_key,
            personal_version: &personal_version,
            known_device_ids: &known_device_ids,
            gossip_resources: &gossip_resources,
        };

        loop {
            tokio::select! {
                _ = cancel.cancelled() => {
                    log::info!("[Sync] Personal listener cancelled");
                    break;
                }
                event = receiver.try_next() => {
                    match event {
                        Ok(Some(iroh_gossip::api::Event::Received(message))) => {
                            log::info!(
                                "[Sync] Received personal gossip message ({} bytes)",
                                message.content.len()
                            );
                            if let Err(e) = handle_personal_received(&hctx, &message.content).await {
                                log::warn!("[Sync] Failed to process personal blob: {}", e);
                            }
                        }
                        Ok(Some(iroh_gossip::api::Event::NeighborUp(node_id))) => {
                            log::info!("[Sync] Personal peer connected: {}", node_id);
                            let peer_repo = PersonalPeerRepository::new(pool.clone());
                            if let Err(e) = peer_repo.upsert(&node_id.to_string()).await {
                                log::warn!("[Sync] Failed to upsert personal peer: {}", e);
                            }
                        }
                        Ok(Some(iroh_gossip::api::Event::NeighborDown(node_id))) => {
                            log::info!("[Sync] Personal peer disconnected: {}", node_id);
                        }
                        Ok(Some(iroh_gossip::api::Event::Lagged)) => {
                            log::warn!("[Sync] Personal topic lagged");
                        }
                        Ok(None) => {
                            log::info!("[Sync] Personal gossip stream ended");
                            break;
                        }
                        Err(e) => {
                            log::error!("[Sync] Personal gossip stream error: {}", e);
                            break;
                        }
                    }
                }
            }
        }
    });
}

async fn handle_personal_received(
    ctx: &PersonalHandlerCtx<'_>,
    content: &[u8],
) -> Result<()> {
    let raw: String = serde_json::from_slice(content)
        .map_err(|e| AppError::Sync(format!("Invalid personal message wrapper: {e}")))?;

    let payload = match decrypt_personal_blob(&raw, ctx.secret_key) {
        Ok(p) => p,
        Err(e) => {
            log::debug!("[Sync] Could not decrypt personal blob (likely from another user): {e}");
            return Ok(());
        }
    };

    let local_version = *ctx.personal_version.read().await;
    if payload.version <= local_version {
        log::debug!(
            "[Sync] Ignoring old personal blob v{} (local v{})",
            payload.version,
            local_version
        );
        return Ok(());
    }

    *ctx.personal_version.write().await = payload.version;
    *ctx.known_device_ids.write().await = payload.device_node_ids.clone();

    let peer_repo = PersonalPeerRepository::new(ctx.pool.clone());
    if let Err(e) = peer_repo.replace_all(&payload.device_node_ids).await {
        log::warn!("[Sync] Failed to persist personal peers: {}", e);
    }

    reconcile_teams(ctx, &payload.teams).await;

    Ok(())
}

/// Reconciles remote team list with local state.
/// Only adds new teams, never removes existing ones.
async fn reconcile_teams(
    ctx: &PersonalHandlerCtx<'_>,
    remote_teams: &[PersonalTeamEntry],
) {
    let team_repo = TeamRepository::new(ctx.pool.clone());
    let res = &ctx.gossip_resources;

    for entry in remote_teams {
        match team_repo.exists(&entry.team_id).await {
            Ok(true) => continue,
            Ok(false) => {}
            Err(e) => {
                log::warn!(
                    "[Sync] Failed to check team {} existence: {}",
                    entry.team_id,
                    e
                );
                continue;
            }
        }

        let now = chrono::Utc::now().to_rfc3339();
        let vk = if entry.trusted_verifying_key.is_empty() {
            None
        } else {
            Some(entry.trusted_verifying_key.as_str())
        };

        if let Err(e) = team_repo
            .create_with_id(&entry.team_id, &now, &now, None, vk)
            .await
        {
            log::warn!(
                "[Sync] Failed to create placeholder for team {}: {}",
                entry.team_id,
                e
            );
            continue;
        }

        log::info!(
            "[Sync] Created placeholder for new team {} from personal blob",
            entry.team_id
        );

        // Set version=0 so the listener will accept the first blob it receives
        res.blob_versions
            .write()
            .await
            .insert(entry.team_id.clone(), 0);

        if let Err(e) = super::subscribe_team_gossip(
            res,
            ctx.pool,
            ctx.app,
            &entry.team_id,
            &entry.topic_id,
            ctx.secret_key,
        )
        .await
        {
            log::warn!(
                "[Sync] Failed to subscribe team {} gossip: {}",
                entry.team_id,
                e
            );
            continue;
        }

        log::info!(
            "[Sync] Subscribed new team {} from personal blob reconciliation",
            entry.team_id
        );
    }

    let _ = ctx.app.emit(events::PERSONAL_BLOB_UPDATED, ());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::identity::service as identity_service;

    #[test]
    fn test_encrypt_decrypt_personal_blob_roundtrip() {
        let kp = identity_service::test_keypair();
        let payload = PersonalBlobPayload {
            version: 42,
            teams: vec![PersonalTeamEntry {
                team_id: "team-1".into(),
                topic_id: "abcdef".into(),
                trusted_verifying_key: "vk-123".into(),
            }],
            device_node_ids: vec!["node-a".into(), "node-b".into()],
        };

        let encrypted = encrypt_personal_blob(&payload, &kp.public_key).unwrap();
        let decrypted = decrypt_personal_blob(&encrypted, &kp.private_key).unwrap();

        assert_eq!(decrypted.version, 42);
        assert_eq!(decrypted.teams.len(), 1);
        assert_eq!(decrypted.teams[0].team_id, "team-1");
        assert_eq!(decrypted.device_node_ids.len(), 2);
    }

    #[test]
    fn test_decrypt_personal_blob_wrong_key_fails() {
        let kp1 = identity_service::test_keypair();
        let kp2 = identity_service::test_keypair();

        let payload = PersonalBlobPayload {
            version: 1,
            teams: vec![],
            device_node_ids: vec![],
        };

        let encrypted = encrypt_personal_blob(&payload, &kp1.public_key).unwrap();
        let result = decrypt_personal_blob(&encrypted, &kp2.private_key);
        assert!(result.is_err());
    }

    #[test]
    fn test_personal_blob_serialization() {
        let payload = PersonalBlobPayload {
            version: 5,
            teams: vec![
                PersonalTeamEntry {
                    team_id: "t1".into(),
                    topic_id: "topic1".into(),
                    trusted_verifying_key: "vk1".into(),
                },
                PersonalTeamEntry {
                    team_id: "t2".into(),
                    topic_id: "topic2".into(),
                    trusted_verifying_key: "vk2".into(),
                },
            ],
            device_node_ids: vec!["dev1".into()],
        };

        let json = serde_json::to_string(&payload).unwrap();
        let parsed: PersonalBlobPayload = serde_json::from_str(&json).unwrap();

        assert_eq!(parsed.version, 5);
        assert_eq!(parsed.teams.len(), 2);
        assert_eq!(parsed.device_node_ids.len(), 1);
    }
}
