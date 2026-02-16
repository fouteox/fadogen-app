//! Background task for gossip event loop per team.

use std::collections::HashMap;
use std::sync::Arc;

use bytes::Bytes;
use futures_lite::StreamExt;
use iroh::Endpoint;
use iroh_gossip::api::{Event, GossipReceiver, GossipSender};
use tauri::{AppHandle, Emitter};
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;

use super::peers::PeerRepository;
use super::protocol::SyncMessage;
use crate::domain::teams::{crypto, envelope, repository::TeamRepository};
use crate::shared::constants::events;

const JITTER_BASE_MS: u64 = 50;
const JITTER_RANGE_MS: u64 = 150;

type BlobVersions = Arc<RwLock<HashMap<String, u64>>>;

/// All context needed to run a team's gossip listener.
pub struct ListenerContext {
    pub app: AppHandle,
    pub endpoint: Endpoint,
    pub team_repo: TeamRepository,
    pub peer_repo: PeerRepository,
    pub team_id: String,
    pub secret_key: String,
    pub blob_versions: BlobVersions,
    pub sender: GossipSender,
    pub receiver: GossipReceiver,
    pub cancel: CancellationToken,
}

/// Borrowed references shared by event handlers within a single listener task.
struct HandlerCtx<'a> {
    app: &'a AppHandle,
    endpoint: &'a Endpoint,
    team_repo: &'a TeamRepository,
    peer_repo: &'a PeerRepository,
    team_id: &'a str,
    secret_key: &'a str,
    blob_versions: &'a BlobVersions,
    sender: &'a GossipSender,
}

/// Spawns a background task that processes gossip events for a team.
pub fn spawn_team_listener(ctx: ListenerContext) {
    let ListenerContext {
        app, endpoint, team_repo, peer_repo, team_id, secret_key,
        blob_versions, sender, mut receiver, cancel,
    } = ctx;

    tokio::spawn(async move {
        let hctx = HandlerCtx {
            app: &app,
            endpoint: &endpoint,
            team_repo: &team_repo,
            peer_repo: &peer_repo,
            team_id: &team_id,
            secret_key: &secret_key,
            blob_versions: &blob_versions,
            sender: &sender,
        };

        loop {
            tokio::select! {
                _ = cancel.cancelled() => {
                    log::info!("[Sync] Listener cancelled for team {}", team_id);
                    break;
                }
                event = receiver.try_next() => {
                    match event {
                        Ok(Some(event)) => {
                            handle_event(&hctx, event).await;
                        }
                        Ok(None) => {
                            log::info!("[Sync] Gossip stream ended for team {}", team_id);
                            break;
                        }
                        Err(e) => {
                            log::error!("[Sync] Gossip stream error for team {}: {}", team_id, e);
                            break;
                        }
                    }
                }
            }
        }
    });
}

async fn handle_event(ctx: &HandlerCtx<'_>, event: Event) {
    match event {
        Event::Received(message) => {
            log::info!(
                "[Sync] Received gossip message for team {} ({} bytes)",
                ctx.team_id,
                message.content.len()
            );
            if let Err(e) = handle_received(ctx, &message.content).await {
                log::warn!("[Sync] Failed to process blob for team {}: {}", ctx.team_id, e);
            }
        }
        Event::NeighborUp(node_id) => {
            log::info!("[Sync] Peer connected for team {}: {}", ctx.team_id, node_id);
            // Extract relay URL from remote info if available
            let relay_url = ctx.endpoint.remote_info(node_id).await.and_then(|info| {
                info.into_addrs().find_map(|addr_info| {
                    if let iroh::TransportAddr::Relay(url) = addr_info.into_addr() {
                        Some(url.to_string())
                    } else {
                        None
                    }
                })
            });
            let _ = ctx.peer_repo
                .upsert_peer(ctx.team_id, &node_id.to_string(), relay_url.as_deref())
                .await;
            let _ = ctx.app.emit(events::TEAM_PEER_CONNECTED, serde_json::json!({
                "teamId": ctx.team_id,
                "nodeId": node_id.to_string(),
            }));
            push_current_blob(ctx.team_repo, ctx.team_id, ctx.blob_versions, ctx.sender).await;
        }
        Event::NeighborDown(node_id) => {
            log::info!("[Sync] Peer disconnected for team {}: {}", ctx.team_id, node_id);
            let _ = ctx.app.emit(events::TEAM_PEER_DISCONNECTED, serde_json::json!({
                "teamId": ctx.team_id,
                "nodeId": node_id.to_string(),
            }));
        }
        Event::Lagged => {
            log::warn!("[Sync] Lagged on team {}, some messages may have been missed", ctx.team_id);
            push_current_blob(ctx.team_repo, ctx.team_id, ctx.blob_versions, ctx.sender).await;
        }
    }
}

async fn handle_received(
    ctx: &HandlerCtx<'_>,
    content: &[u8],
) -> crate::error::Result<()> {
    // 1. Deserialize SyncMessage
    let msg: SyncMessage = serde_json::from_slice(content)
        .map_err(|e| crate::error::AppError::Sync(format!("Invalid sync message: {}", e)))?;

    // 2. Anti-replay: check in-memory version
    let local_version = ctx.blob_versions.read().await.get(ctx.team_id).copied().unwrap_or(0);

    if msg.version < local_version {
        log::debug!("[Sync] Ignoring old version {} < {} for team {}, re-pushing ours", msg.version, local_version, ctx.team_id);
        push_current_blob(ctx.team_repo, ctx.team_id, ctx.blob_versions, ctx.sender).await;
        return Ok(());
    }

    if msg.version == local_version {
        if let Ok(Some(local_blob)) = ctx.team_repo.get_blob(ctx.team_id).await {
            let local_hash = crypto::sha256_hex(local_blob.as_bytes());
            match msg.blob_hash.cmp(&local_hash) {
                std::cmp::Ordering::Equal => {
                    log::debug!("[Sync] Same blob already stored for team {}, ignoring", ctx.team_id);
                    return Ok(());
                }
                std::cmp::Ordering::Less => {
                    log::debug!("[Sync] Tiebreaker: keeping local blob for team {}, re-pushing ours", ctx.team_id);
                    push_current_blob(ctx.team_repo, ctx.team_id, ctx.blob_versions, ctx.sender).await;
                    return Ok(());
                }
                std::cmp::Ordering::Greater => {
                    // Remote hash wins, fall through to accept
                }
            }
        }
    }

    // 3. Verify hash
    let computed_hash = crypto::sha256_hex(msg.blob.as_bytes());
    if computed_hash != msg.blob_hash {
        log::warn!("[Sync] Hash mismatch for team {}, ignoring", ctx.team_id);
        return Ok(());
    }

    // 4. Decrypt and verify signature
    let trusted_vk = ctx.team_repo.get_trusted_verifying_key(ctx.team_id).await?;
    let decrypted = envelope::decrypt_team_blob(
        &msg.blob,
        ctx.secret_key,
        trusted_vk.as_deref(),
    )?;

    // 5. Save blob, verifying key, integrations, and servers atomically
    let integration_rows: Vec<_> = decrypted.payload.integrations.iter().map(Into::into).collect();
    let server_rows: Vec<_> = decrypted.payload.servers.iter().map(Into::into).collect();

    ctx.team_repo
        .apply_remote_blob(
            ctx.team_id,
            &msg.blob,
            &decrypted.team_verifying_key,
            &integration_rows,
            &server_rows,
        )
        .await?;

    // Update in-memory version
    ctx.blob_versions
        .write()
        .await
        .insert(ctx.team_id.to_string(), msg.version);

    log::info!(
        "[Sync] Applied remote blob v{} for team {}",
        msg.version,
        ctx.team_id
    );

    // 6. Emit event for frontend
    let _ = ctx.app.emit(events::TEAM_BLOB_UPDATED, serde_json::json!({
        "teamId": ctx.team_id,
    }));

    Ok(())
}

/// Re-broadcasts the current local blob so that stale peers converge.
async fn push_current_blob(
    team_repo: &TeamRepository,
    team_id: &str,
    blob_versions: &BlobVersions,
    sender: &GossipSender,
) {
    let version = blob_versions.read().await.get(team_id).copied().unwrap_or(0);
    if version == 0 {
        return;
    }

    let blob = match team_repo.get_blob(team_id).await {
        Ok(Some(b)) => b,
        _ => return,
    };

    // Jitter to avoid thundering herd when multiple peers reconnect simultaneously
    let jitter = std::time::Duration::from_millis(JITTER_BASE_MS + u64::from(fastrand::u8(..)) * JITTER_RANGE_MS / 255);
    tokio::time::sleep(jitter).await;

    // Re-check version after jitter — skip if a newer write happened in the meantime
    let current_version = blob_versions.read().await.get(team_id).copied().unwrap_or(0);
    if current_version != version {
        log::debug!("[Sync] Skipping re-push for team {}: version changed {} -> {}", team_id, version, current_version);
        return;
    }

    let msg = SyncMessage::new(blob, version);

    let Ok(payload) = serde_json::to_vec(&msg) else {
        log::warn!("[Sync] Failed to serialize re-push message for team {}", team_id);
        return;
    };

    let payload_len = payload.len();
    if let Err(e) = sender.broadcast(Bytes::from(payload)).await {
        log::warn!("[Sync] Re-push failed for team {}: {}", team_id, e);
    } else {
        log::info!("[Sync] Re-pushed blob v{} for team {} ({} bytes)", version, team_id, payload_len);
    }
}
