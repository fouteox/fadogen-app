//! Personal topic for cross-device team list synchronization.
//!
//! Each user has a unique gossip topic derived from their AGE private key.
//! All their devices subscribe to this topic and broadcast/receive the list
//! of teams so a new device can auto-discover existing teams.

mod topic;

use std::collections::HashMap;
use std::sync::Arc;

use bytes::Bytes;
use futures_lite::StreamExt;
use iroh_gossip::{Gossip, GossipReceiver, GossipSender, TopicId};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;

use super::peers::{PeerRepository, PersonalPeerRepository};
use super::state::TeamTopicHandle;
use crate::domain::teams::error::{Result, TeamError};
use crate::domain::teams::{crypto, repository::TeamRepository};
use crate::shared::constants::events;
use crate::shared::event_emitter::EventEmitter;
use crate::shared::events as typed_events;

/// Shared gossip resources needed for team subscription from the personal listener.
pub struct GossipResources {
    pub gossip: Gossip,
    pub endpoint: iroh::Endpoint,
    pub published: super::blob_transfer::PublishedBlobs,
    pub fetch_gate: Arc<super::fetch_gate::FetchGate>,
    pub announcement_sequence: Arc<super::announcement_sequence::AnnouncementSequence>,
    pub topics: Arc<RwLock<HashMap<String, TeamTopicHandle>>>,
    pub blob_versions: super::state::BlobVersions,
    pub parent_cancel: CancellationToken,
    pub own_node_id: String,
}

/// A team entry in the personal blob payload.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersonalTeamEntry {
    pub team_id: String,
    pub topic_id: String,
    /// Control-plane TOFU anchor: the pinned genesis-op hash a new device pins for the
    /// team placeholder so it can authenticate the blob when it arrives over gossip.
    pub trusted_genesis_hash: String,
}

/// Payload broadcast over the personal gossip topic.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersonalBlobPayload {
    pub version: u64,
    pub teams: Vec<PersonalTeamEntry>,
    pub device_node_ids: Vec<String>,
    pub github_token: Option<String>,
}

/// All context needed to run the personal gossip listener.
pub struct PersonalListenerContext {
    pub emitter: EventEmitter,
    pub pool: SqlitePool,
    pub personal_peer_repo: PersonalPeerRepository,
    pub team_repo: TeamRepository,
    pub peer_repo: PeerRepository,
    pub secret_key: String,
    pub own_node_id: String,
    pub personal_sender: GossipSender,
    pub receiver: GossipReceiver,
    pub cancel: CancellationToken,
    pub personal_version: Arc<RwLock<u64>>,
    pub gossip_resources: GossipResources,
    /// Personal gossip topic, used to re-inject bootstrap peers while unjoined.
    pub topic_id: TopicId,
}

/// Borrowed references shared by personal event handlers within the listener task.
struct PersonalHandlerCtx<'a> {
    emitter: &'a EventEmitter,
    pool: &'a SqlitePool,
    personal_peer_repo: &'a PersonalPeerRepository,
    team_repo: &'a TeamRepository,
    peer_repo: &'a PeerRepository,
    secret_key: &'a str,
    own_node_id: &'a str,
    personal_sender: &'a GossipSender,
    personal_version: &'a Arc<RwLock<u64>>,
    gossip_resources: &'a GossipResources,
}

/// Encrypts a personal blob payload for the given AGE public key.
pub fn encrypt_personal_blob(payload: &PersonalBlobPayload, public_key: &str) -> Result<String> {
    let json = serde_json::to_vec(payload)
        .map_err(|e| TeamError::Sync(format!("Failed to serialize personal blob: {e}")))?;
    let encrypted = crypto::encrypt_for_recipients(&json, &[public_key])?;
    Ok(base64::Engine::encode(
        &base64::engine::general_purpose::STANDARD,
        &encrypted,
    ))
}

/// Decrypts a personal blob payload with the given AGE private key.
pub fn decrypt_personal_blob(
    encrypted_b64: &str,
    private_key: &str,
) -> Result<PersonalBlobPayload> {
    let encrypted =
        base64::Engine::decode(&base64::engine::general_purpose::STANDARD, encrypted_b64)
            .map_err(|e| TeamError::Sync(format!("Invalid personal blob base64: {e}")))?;

    let decrypted = crypto::decrypt(&encrypted, private_key)?;

    serde_json::from_slice(&decrypted)
        .map_err(|e| TeamError::Sync(format!("Failed to parse personal blob: {e}")))
}

/// Builds the personal payload from the current DB state.
pub async fn build_personal_payload(
    pool: &SqlitePool,
    secret_key: &str,
    own_node_id: &str,
    version: u64,
) -> Result<PersonalBlobPayload> {
    let service =
        crate::domain::teams::service::TeamService::with_key(pool.clone(), secret_key.to_string());
    let teams_info = service.get_all_with_topic().await?;

    let entries = teams_info
        .into_iter()
        .map(|team| PersonalTeamEntry {
            team_id: team.team_id,
            topic_id: team.topic_id,
            trusted_genesis_hash: team.trusted_genesis_hash,
        })
        .collect();

    let mut device_ids = PersonalPeerRepository::new(pool.clone()).node_ids().await?;
    if !device_ids.iter().any(|id| id == own_node_id) {
        device_ids.push(own_node_id.to_string());
    }

    // A missing token requests deletion on peers. A failed read must abort publication.
    let github_token = crate::domain::github::service::get_token().await?;

    Ok(PersonalBlobPayload {
        version,
        teams: entries,
        device_node_ids: device_ids,
        github_token,
    })
}

/// Local edits and reconnects share the same encryption and frame budget.
async fn personal_message(
    pool: &SqlitePool,
    secret_key: &str,
    own_node_id: &str,
    version: u64,
    sender: &GossipSender,
) -> Result<(PersonalBlobPayload, Bytes)> {
    let payload = build_personal_payload(pool, secret_key, own_node_id, version).await?;
    let public_key = crate::domain::identity::service::derive_public_key(secret_key)
        .map_err(|e| TeamError::Identity(e.to_string()))?;
    let encrypted = encrypt_personal_blob(&payload, &public_key)?;
    let wire = serde_json::to_vec(&encrypted)
        .map_err(|e| TeamError::Sync(format!("Serialize personal blob failed: {e}")))?;
    super::protocol::ensure_fits_one_frame(&wire, sender.max_content_size())?;
    Ok((payload, Bytes::from(wire)))
}

/// Spawns the personal topic listener task.
pub fn spawn_personal_listener(ctx: PersonalListenerContext) {
    let PersonalListenerContext {
        emitter,
        pool,
        personal_peer_repo,
        team_repo,
        peer_repo,
        secret_key,
        own_node_id,
        personal_sender,
        mut receiver,
        cancel,
        personal_version,
        gossip_resources,
        topic_id,
    } = ctx;

    tokio::spawn(async move {
        let hctx = PersonalHandlerCtx {
            emitter: &emitter,
            pool: &pool,
            personal_peer_repo: &personal_peer_repo,
            team_repo: &team_repo,
            peer_repo: &peer_repo,
            secret_key: &secret_key,
            own_node_id: &own_node_id,
            personal_sender: &personal_sender,
            personal_version: &personal_version,
            gossip_resources: &gossip_resources,
        };

        // Periodically re-inject bootstrap peers while the topic has no
        // neighbors. iroh-gossip drops unreachable bootstrap peers ~500ms after
        // subscribe with no built-in retry, so this is still required, but it
        // now gates on the native `GossipReceiver::is_joined()` instead of a
        // hand-rolled flag, and only does work while genuinely unjoined.
        let mut reconnect = tokio::time::interval_at(
            tokio::time::Instant::now() + RECONNECT_INTERVAL,
            RECONNECT_INTERVAL,
        );
        reconnect.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

        loop {
            tokio::select! {
                _ = cancel.cancelled() => {
                    log::info!("[Sync] Personal listener cancelled");
                    break;
                }
                _ = reconnect.tick() => {
                    if !receiver.is_joined() {
                        reinject_personal_bootstrap(
                            &gossip_resources.gossip,
                            topic_id,
                            &pool,
                            &own_node_id,
                        )
                        .await;
                    }
                }
                event = receiver.try_next() => {
                    match event {
                        Ok(Some(iroh_gossip::Event::Received(message))) => {
                            log::info!(
                                "[Sync] Received personal gossip message ({} bytes)",
                                message.content.len()
                            );
                            if let Err(e) = handle_personal_received(&hctx, &message.content).await {
                                log::warn!("[Sync] Failed to process personal blob: {}", e);
                            }
                        }
                        Ok(Some(iroh_gossip::Event::NeighborUp(node_id))) => {
                            log::info!("[Sync] Personal peer connected: {}", node_id);
                            if let Err(e) = hctx.personal_peer_repo.upsert(&node_id.to_string()).await {
                                log::warn!("[Sync] Failed to upsert personal peer: {}", e);
                            }
                            push_current_personal_blob(&hctx).await;
                        }
                        Ok(Some(iroh_gossip::Event::NeighborDown(node_id))) => {
                            log::info!("[Sync] Personal peer disconnected: {}", node_id);
                        }
                        Ok(Some(iroh_gossip::Event::Lagged)) => {
                            log::warn!("[Sync] Personal topic lagged");
                        }
                        Ok(Some(_)) => {}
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

/// Re-broadcasts the current personal blob so that peers who missed it can converge.
async fn push_current_personal_blob(ctx: &PersonalHandlerCtx<'_>) {
    let version = *ctx.personal_version.read().await;
    if version == 0 {
        log::info!("[Sync] Personal re-push skipped: version is 0 (no broadcast yet)");
        return;
    }

    // Jitter to avoid thundering herd on simultaneous peer reconnects
    super::sleep_jitter().await;

    // Re-check version after jitter, skip if a newer write happened in the meantime
    let current_version = *ctx.personal_version.read().await;
    if current_version != version {
        log::debug!(
            "[Sync] Skipping personal re-push: version changed {} -> {}",
            version,
            current_version
        );
        return;
    }

    let result = personal_message(
        ctx.pool,
        ctx.secret_key,
        ctx.own_node_id,
        version,
        ctx.personal_sender,
    )
    .await;
    let (_, wire) = match result {
        Ok(message) => message,
        Err(e) => {
            log::warn!("[Sync] Failed to prepare personal re-push: {e}");
            return;
        }
    };
    if let Err(e) = ctx.personal_sender.broadcast(wire).await {
        log::warn!("[Sync] Personal re-push broadcast failed: {e}");
    }
}

async fn handle_personal_received(ctx: &PersonalHandlerCtx<'_>, content: &[u8]) -> Result<()> {
    let raw: String = serde_json::from_slice(content)
        .map_err(|e| TeamError::Sync(format!("Invalid personal message wrapper: {e}")))?;

    let payload = match decrypt_personal_blob(&raw, ctx.secret_key) {
        Ok(p) => p,
        Err(e) => {
            log::debug!("[Sync] Could not decrypt personal blob (likely from another user): {e}");
            return Ok(());
        }
    };

    let mut version = ctx.personal_version.write().await;
    let local_version = *version;

    log::debug!(
        "[Sync] Personal blob received: remote_v={}, local_v={}, remote_teams={}, remote_devices={}",
        payload.version,
        local_version,
        payload.teams.len(),
        payload.device_node_ids.len()
    );

    if payload.version < local_version {
        log::info!(
            "[Sync] Ignoring old personal blob v{} (local v{}), {} team(s), {} device(s)",
            payload.version,
            local_version,
            payload.teams.len(),
            payload.device_node_ids.len()
        );
        return Ok(());
    }

    if payload.version == local_version {
        // Same version: merge any device IDs and teams we don't already know about.
        // This handles the bootstrap collision where two devices each create v1
        // independently with complementary device/team lists.
        let added = ctx
            .personal_peer_repo
            .merge(&payload.device_node_ids)
            .await?;
        let devices = ctx.personal_peer_repo.node_ids().await?;
        drop(version);
        let new_teams = reconcile_teams(ctx, &payload.teams, &devices).await;

        // Token is a scalar value, skip reconciliation on same-version to avoid
        // ping-pong when both devices changed the token offline at the same version.
        // Only higher-version blobs (last-writer-wins) reconcile the token.

        if added == 0 && new_teams == 0 {
            log::info!(
                "[Sync] Ignoring same-version personal blob v{}, no new data",
                local_version
            );
            return Ok(());
        }

        log::info!(
            "[Sync] Same-version personal blob v{}: {} new device(s), {} new team(s)",
            local_version,
            added,
            new_teams
        );

        ctx.emitter.emit_serialized(
            events::PERSONAL_BLOB_UPDATED,
            &typed_events::PersonalBlobUpdated,
        );
        return Ok(());
    }

    // Keep failed writes retryable and seed new teams with the incoming devices.
    i64::try_from(payload.version)
        .map_err(|_| TeamError::Sync("Personal version exceeds SQLite range".into()))?;
    reconcile_github_token(&payload.github_token).await?;
    ctx.personal_peer_repo
        .replace_snapshot(&payload.device_node_ids, payload.version)
        .await?;
    *version = payload.version;
    drop(version);
    reconcile_teams(ctx, &payload.teams, &payload.device_node_ids).await;

    ctx.emitter.emit_serialized(
        events::PERSONAL_BLOB_UPDATED,
        &typed_events::PersonalBlobUpdated,
    );
    Ok(())
}

#[derive(Debug, PartialEq)]
enum TokenAction {
    Store(String),
    Delete,
    NoOp,
}

fn compute_token_action(local: Option<&str>, remote: &Option<String>) -> TokenAction {
    match (local, remote.as_deref()) {
        (l, r) if l == r => TokenAction::NoOp,
        (_, Some(token)) => TokenAction::Store(token.to_string()),
        (_, None) => TokenAction::Delete,
    }
}

/// A missing token in an authoritative snapshot propagates a deletion.
pub(crate) async fn reconcile_github_token(
    remote_token: &Option<String>,
) -> crate::infra::error::Result<()> {
    use crate::domain::github::service;
    let local_token = service::get_token().await?;
    match compute_token_action(local_token.as_deref(), remote_token) {
        TokenAction::Store(token) => service::store_token(&token).await,
        TokenAction::Delete => service::delete_token().await,
        TokenAction::NoOp => Ok(()),
    }
}

/// Reconciles remote team list with local state.
/// Only adds new teams, never removes existing ones.
/// Returns the number of newly created teams.
async fn reconcile_teams(
    ctx: &PersonalHandlerCtx<'_>,
    remote_teams: &[PersonalTeamEntry],
    device_ids: &[String],
) -> usize {
    let team_repo = ctx.team_repo;
    let res = &ctx.gossip_resources;
    let mut added = 0;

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

        let now = crate::infra::now_rfc3339();
        let genesis = if entry.trusted_genesis_hash.is_empty() {
            None
        } else {
            Some(entry.trusted_genesis_hash.as_str())
        };

        if let Err(e) = team_repo
            .create_with_id(&entry.team_id, &now, &now, None, genesis)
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

        // Seed team_peers with known device NodeIds so gossip has bootstrap peers.
        // Without this, the team_peers table would be empty for the new team and
        // iroh-gossip couldn't connect to any peer on the topic.
        let peer_repo = ctx.peer_repo;
        for node_id in device_ids {
            if let Err(e) = peer_repo.upsert_peer(&entry.team_id, node_id).await {
                log::warn!(
                    "[Sync] Failed to seed team peer {} for team {}: {}",
                    node_id,
                    entry.team_id,
                    e
                );
            }
        }

        if let Err(e) = super::subscriptions::subscribe_team_gossip(
            res,
            ctx.pool,
            ctx.emitter,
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
        added += 1;
    }

    added
}

/// Interval between bootstrap re-injection attempts while the personal topic has
/// no neighbors. Lengthened from the original 30s now that discovery (pkarr
/// publish + n0 DNS lookup) handles most address resolution on its own.
const RECONNECT_INTERVAL: std::time::Duration = std::time::Duration::from_secs(60);

/// Re-injects known bootstrap peers into the personal gossip topic.
///
/// iroh-gossip drops unreachable bootstrap peers ~500ms after subscribe with no
/// built-in retry, so a device that was offline when we first subscribed would
/// never be retried. Re-subscribing pushes the current peer set back into
/// HyParView's passive view. The returned `GossipTopic` is intentionally
/// dropped: we only want the bootstrap injection, not a second subscription.
async fn reinject_personal_bootstrap(
    gossip: &Gossip,
    topic_id: TopicId,
    pool: &SqlitePool,
    own_node_id: &str,
) {
    let peer_repo = PersonalPeerRepository::new(pool.clone());
    let peers = match peer_repo.node_ids().await {
        Ok(p) => p,
        Err(e) => {
            log::warn!("[Sync] Reconnect: failed to load personal peers: {}", e);
            return;
        }
    };

    let bootstrap = super::peers::bootstrap(peers.iter().map(String::as_str), own_node_id);
    if bootstrap.is_empty() {
        return;
    }

    log::info!(
        "[Sync] Personal topic not joined, re-injecting {} bootstrap peer(s)",
        bootstrap.len()
    );

    match gossip
        .subscribe_with_opts(
            topic_id,
            iroh_gossip::JoinOptions::with_bootstrap(bootstrap),
        )
        .await
    {
        Ok(_) => log::debug!("[Sync] Personal re-subscribe succeeded"),
        Err(e) => log::warn!("[Sync] Personal re-subscribe failed: {}", e),
    }
}

#[cfg(test)]
mod tests;
