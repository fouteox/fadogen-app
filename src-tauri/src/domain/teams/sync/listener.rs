//! Background task for gossip event loop per team.

use std::collections::HashMap;
use std::sync::Arc;

use bytes::Bytes;
use futures_lite::StreamExt;
use iroh_gossip::api::{Event, GossipReceiver, GossipSender};
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;

use super::peers::PeerRepository;
use super::protocol::SyncMessage;
use super::state::TeamTopicHandle;
use crate::domain::teams::error::TeamError;
use crate::domain::teams::{crypto, envelope, repository::TeamRepository};
use crate::shared::constants::events;
use crate::shared::event_emitter::EventEmitter;
use crate::shared::events as typed_events;

type BlobVersions = Arc<RwLock<HashMap<String, u64>>>;

/// All context needed to run a team's gossip listener.
pub struct ListenerContext {
    pub emitter: EventEmitter,
    pub team_repo: TeamRepository,
    pub peer_repo: PeerRepository,
    pub team_id: String,
    pub secret_key: String,
    pub blob_versions: BlobVersions,
    pub sender: GossipSender,
    pub receiver: GossipReceiver,
    pub cancel: CancellationToken,
    /// Shared topic handles map for self-cleanup on eviction.
    pub topics: Arc<RwLock<HashMap<String, TeamTopicHandle>>>,
}

/// Borrowed references shared by event handlers within a single listener task.
struct HandlerCtx<'a> {
    emitter: &'a EventEmitter,
    team_repo: &'a TeamRepository,
    peer_repo: &'a PeerRepository,
    team_id: &'a str,
    secret_key: &'a str,
    blob_versions: &'a BlobVersions,
    sender: &'a GossipSender,
    topics: &'a Arc<RwLock<HashMap<String, TeamTopicHandle>>>,
}

/// Spawns a background task that processes gossip events for a team.
pub fn spawn_team_listener(ctx: ListenerContext) {
    let ListenerContext {
        emitter,
        team_repo,
        peer_repo,
        team_id,
        secret_key,
        blob_versions,
        sender,
        mut receiver,
        cancel,
        topics,
    } = ctx;

    tokio::spawn(async move {
        let hctx = HandlerCtx {
            emitter: &emitter,
            team_repo: &team_repo,
            peer_repo: &peer_repo,
            team_id: &team_id,
            secret_key: &secret_key,
            blob_versions: &blob_versions,
            sender: &sender,
            topics: &topics,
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
                log::warn!(
                    "[Sync] Failed to process blob for team {}: {}",
                    ctx.team_id,
                    e
                );
            }
        }
        Event::NeighborUp(node_id) => {
            log::info!(
                "[Sync] Peer connected for team {}: {}",
                ctx.team_id,
                node_id
            );
            if let Err(e) = ctx
                .peer_repo
                .upsert_peer(ctx.team_id, &node_id.to_string())
                .await
            {
                log::warn!(
                    "[Sync] Failed to upsert peer for team {}: {}",
                    ctx.team_id,
                    e
                );
            }
            ctx.emitter.emit_serialized(
                events::TEAM_PEER_CONNECTED,
                &typed_events::TeamPeerConnected {
                    team_id: ctx.team_id.to_string(),
                    node_id: node_id.to_string(),
                },
            );
            push_current_blob(ctx.team_repo, ctx.team_id, ctx.blob_versions, ctx.sender).await;
        }
        Event::NeighborDown(node_id) => {
            log::info!(
                "[Sync] Peer disconnected for team {}: {}",
                ctx.team_id,
                node_id
            );
            ctx.emitter.emit_serialized(
                events::TEAM_PEER_DISCONNECTED,
                &typed_events::TeamPeerDisconnected {
                    team_id: ctx.team_id.to_string(),
                    node_id: node_id.to_string(),
                },
            );
        }
        Event::Lagged => {
            log::warn!(
                "[Sync] Lagged on team {}, some messages may have been missed",
                ctx.team_id
            );
            push_current_blob(ctx.team_repo, ctx.team_id, ctx.blob_versions, ctx.sender).await;
        }
    }
}

async fn handle_received(
    ctx: &HandlerCtx<'_>,
    content: &[u8],
) -> crate::domain::teams::error::Result<()> {
    let msg: SyncMessage = serde_json::from_slice(content)
        .map_err(|e| TeamError::Sync(format!("Invalid sync message: {e}")))?;

    // 1. Integrity check
    let computed_hash = crypto::sha256_hex(msg.blob.as_bytes());
    if computed_hash != msg.blob_hash {
        log::warn!("[Sync] Hash mismatch for team {}, ignoring", ctx.team_id);
        return Ok(());
    }

    let local_version = ctx
        .blob_versions
        .read()
        .await
        .get(ctx.team_id)
        .copied()
        .unwrap_or(0);

    // 2. Older version → reject, push ours
    if msg.version < local_version {
        log::debug!(
            "[Sync] Ignoring old version {} < {} for team {}, re-pushing ours",
            msg.version,
            local_version,
            ctx.team_id
        );
        push_current_blob(ctx.team_repo, ctx.team_id, ctx.blob_versions, ctx.sender).await;
        return Ok(());
    }

    // 3. Same version, same hash → skip (no decryption needed)
    if msg.version == local_version
        && let Ok(Some(local_blob)) = ctx.team_repo.get_blob(ctx.team_id).await
    {
        let local_hash = crypto::sha256_hex(local_blob.as_bytes());
        if msg.blob_hash == local_hash {
            log::debug!(
                "[Sync] Same blob already stored for team {}, ignoring",
                ctx.team_id
            );
            return Ok(());
        }
    }

    // 4. Decrypt and authenticate the remote blob.
    //
    // SECURITY: `msg.blob` and `msg.version` live OUTSIDE the signed envelope and
    // are fully attacker-controlled. Any destructive action (eviction) must be
    // derived only from a blob that decrypts AND whose Ed25519 signature + key
    // chain verify. A frame we cannot authenticate is always ignored, never
    // actioned, so a remote peer cannot trigger local team deletion.
    let trusted_vk = ctx.team_repo.get_trusted_verifying_key(ctx.team_id).await?;
    let decrypt_result =
        envelope::decrypt_team_blob(&msg.blob, ctx.secret_key, trusted_vk.as_deref());
    let self_public_key = crypto::public_key_from_secret(ctx.secret_key)?;

    let decrypted_remote =
        match classify_remote_frame(msg.version, decrypt_result, &self_public_key) {
            RemoteFrame::Ignore => {
                log::debug!(
                    "[Sync] Ignoring unauthenticated or inconsistent frame for team {}",
                    ctx.team_id
                );
                return Ok(());
            }
            RemoteFrame::Evicted => {
                handle_eviction(ctx).await;
                return Ok(());
            }
            RemoteFrame::Accept(decrypted) => *decrypted,
        };

    // 5. Same version, different hash → conflict
    if msg.version == local_version {
        if decrypted_remote.is_admin {
            return handle_merge(ctx, &msg, &decrypted_remote, trusted_vk.as_deref()).await;
        }
        // Non-admin: hash tiebreaker
        if let Ok(Some(local_blob)) = ctx.team_repo.get_blob(ctx.team_id).await {
            let local_hash = crypto::sha256_hex(local_blob.as_bytes());
            if msg.blob_hash <= local_hash {
                log::debug!(
                    "[Sync] Tiebreaker: keeping local blob for team {}, re-pushing ours",
                    ctx.team_id
                );
                push_current_blob(ctx.team_repo, ctx.team_id, ctx.blob_versions, ctx.sender).await;
                return Ok(());
            }
        }
    }

    // 6. Newer version or tiebreaker won → apply remote (persist the *signed* version)
    apply_and_emit(ctx, &msg.blob, decrypted_remote.version, &decrypted_remote).await
}

/// Security verdict for a received frame, decided after attempting to decrypt
/// and verify it against the team's trusted key chain.
enum RemoteFrame {
    /// Unauthenticated or self-inconsistent — drop without any side effect.
    Ignore,
    /// Authenticated proof that we are no longer a member — clean up locally.
    Evicted,
    /// Authenticated and version-consistent — proceed with apply/merge.
    Accept(Box<envelope::DecryptedTeam>),
}

/// Classifies a received frame from its decryption outcome.
///
/// Eviction is only ever returned for an authenticated blob whose verified
/// member set no longer contains our own age public key. An undecryptable frame
/// (forged, or simply not addressed to us) is ignored, so a remote peer can
/// never trigger local team deletion with an unauthenticated message.
fn classify_remote_frame(
    wire_version: u64,
    decrypt_result: crate::domain::teams::error::Result<envelope::DecryptedTeam>,
    self_public_key: &str,
) -> RemoteFrame {
    // A frame we cannot decrypt+verify is unauthenticated — never act on it.
    let Ok(decrypted) = decrypt_result else {
        return RemoteFrame::Ignore;
    };

    // The signed version is authoritative; the wire version is only a cheap
    // pre-decryption hint. Reject frames where they disagree (a replayed blob
    // carrying an inflated wire version would otherwise wedge sync).
    if decrypted.version != wire_version {
        return RemoteFrame::Ignore;
    }

    // Authenticated removal: our age public key is absent from the verified
    // member set. Only an admin holding the team signing key can produce such a
    // blob, so this is a trustworthy eviction signal.
    if !decrypted
        .payload
        .members
        .iter()
        .any(|m| m.public_key == self_public_key)
    {
        return RemoteFrame::Evicted;
    }

    RemoteFrame::Accept(Box::new(decrypted))
}

/// Saves a remote blob, updates the version tracker, and emits a UI event.
async fn apply_and_emit(
    ctx: &HandlerCtx<'_>,
    blob: &str,
    version: u64,
    decrypted: &envelope::DecryptedTeam,
) -> crate::domain::teams::error::Result<()> {
    let integration_rows: Vec<_> = decrypted
        .payload
        .integrations
        .iter()
        .map(Into::into)
        .collect();
    let server_rows: Vec<_> = decrypted.payload.servers.iter().map(Into::into).collect();
    ctx.team_repo
        .apply_remote_blob(
            ctx.team_id,
            blob,
            &decrypted.team_verifying_key,
            &integration_rows,
            &server_rows,
        )
        .await?;
    ctx.blob_versions
        .write()
        .await
        .insert(ctx.team_id.to_string(), version);
    log::info!(
        "[Sync] Applied remote blob v{} for team {}",
        version,
        ctx.team_id
    );
    ctx.emitter.emit_serialized(
        events::TEAM_BLOB_UPDATED,
        &typed_events::TeamBlobUpdated {
            team_id: ctx.team_id.to_string(),
        },
    );
    Ok(())
}

/// Three-way merge for same-version conflicts when the local user is an admin.
async fn handle_merge(
    ctx: &HandlerCtx<'_>,
    msg: &SyncMessage,
    decrypted_remote: &envelope::DecryptedTeam,
    trusted_vk: Option<&str>,
) -> crate::domain::teams::error::Result<()> {
    // 1. Decrypt local blob
    let local_blob = ctx
        .team_repo
        .get_blob(ctx.team_id)
        .await?
        .ok_or_else(|| TeamError::Sync("Local blob missing during merge".into()))?;
    let decrypted_local = envelope::decrypt_team_blob(&local_blob, ctx.secret_key, trusted_vk)?;

    // 2. Try to get base (previous blob)
    let base_payload = ctx
        .team_repo
        .get_previous_blob(ctx.team_id)
        .await?
        .and_then(|prev| envelope::decrypt_team_blob(&prev, ctx.secret_key, trusted_vk).ok())
        .map(|d| d.payload);

    // 3. Merge
    let merged = match &base_payload {
        Some(base) => {
            envelope::three_way_merge(base, &decrypted_local.payload, &decrypted_remote.payload)
        }
        None => {
            // No base available: hash tiebreaker fallback
            let local_hash = crypto::sha256_hex(local_blob.as_bytes());
            if msg.blob_hash > local_hash {
                return apply_and_emit(ctx, &msg.blob, msg.version, decrypted_remote).await;
            }
            push_current_blob(ctx.team_repo, ctx.team_id, ctx.blob_versions, ctx.sender).await;
            return Ok(());
        }
    };

    // 4. Anti ping-pong: if merge produces the same payload as local → hash tiebreaker
    if envelope::payloads_equal(&merged, &decrypted_local.payload) {
        let local_hash = crypto::sha256_hex(local_blob.as_bytes());
        if msg.blob_hash > local_hash {
            return apply_and_emit(ctx, &msg.blob, msg.version, decrypted_remote).await;
        }
        push_current_blob(ctx.team_repo, ctx.team_id, ctx.blob_versions, ctx.sender).await;
        return Ok(());
    }

    // 5. Create merged blob at v+1
    let signing_key = crypto::signing_key_from_base64(decrypted_local.require_signing_key()?)?;
    let verifying_key = crypto::verifying_key_from_base64(&decrypted_local.team_verifying_key)?;
    let merge_version = msg.version + 1;

    let merged_blob = envelope::create_team_blob(
        &merged.members,
        &merged,
        &signing_key,
        &verifying_key,
        &decrypted_local.key_chain,
        merge_version,
    )?;

    // 6. Save, update version, broadcast, emit
    let integration_rows: Vec<_> = merged.integrations.iter().map(Into::into).collect();
    let server_rows: Vec<_> = merged.servers.iter().map(Into::into).collect();
    let vk_b64 = crypto::verifying_key_to_base64(&verifying_key);
    ctx.team_repo
        .apply_remote_blob(
            ctx.team_id,
            &merged_blob,
            &vk_b64,
            &integration_rows,
            &server_rows,
        )
        .await?;
    ctx.blob_versions
        .write()
        .await
        .insert(ctx.team_id.to_string(), merge_version);

    let merged_msg = SyncMessage::new(merged_blob, merge_version);
    let wire = serde_json::to_vec(&merged_msg)
        .map_err(|e| TeamError::Sync(format!("Serialize merged msg: {e}")))?;
    if let Err(e) = ctx.sender.broadcast(Bytes::from(wire)).await {
        log::warn!(
            "[Sync] Failed to broadcast merged blob for team {}: {e}",
            ctx.team_id
        );
    }

    log::info!(
        "[Sync] Merged v{} → v{} for team {}",
        msg.version,
        merge_version,
        ctx.team_id
    );
    ctx.emitter.emit_serialized(
        events::TEAM_BLOB_UPDATED,
        &typed_events::TeamBlobUpdated {
            team_id: ctx.team_id.to_string(),
        },
    );
    Ok(())
}

/// Handles eviction: the user's AGE key can no longer decrypt the team blob,
/// meaning they have been removed from the team by an admin.
async fn handle_eviction(ctx: &HandlerCtx<'_>) {
    log::info!(
        "[Sync] Detected eviction from team {} — cleaning up",
        ctx.team_id
    );

    if let Err(e) = ctx.team_repo.delete(ctx.team_id).await {
        log::error!(
            "[Sync] Failed to delete evicted team {}: {}",
            ctx.team_id,
            e
        );
    }

    ctx.blob_versions.write().await.remove(ctx.team_id);

    if let Some(handle) = ctx.topics.write().await.remove(ctx.team_id) {
        handle.cancel.cancel();
    }

    ctx.emitter.emit_serialized(
        events::TEAM_EVICTED,
        &typed_events::TeamEvicted {
            team_id: ctx.team_id.to_string(),
        },
    );
}

/// Re-broadcasts the current local blob so that stale peers converge.
async fn push_current_blob(
    team_repo: &TeamRepository,
    team_id: &str,
    blob_versions: &BlobVersions,
    sender: &GossipSender,
) {
    let version = blob_versions
        .read()
        .await
        .get(team_id)
        .copied()
        .unwrap_or(0);
    if version == 0 {
        return;
    }

    let blob = match team_repo.get_blob(team_id).await {
        Ok(Some(b)) => b,
        _ => return,
    };

    // Jitter to avoid thundering herd on simultaneous peer reconnects
    super::sleep_jitter().await;

    // Re-check version after jitter — skip if a newer write happened in the meantime
    let current_version = blob_versions
        .read()
        .await
        .get(team_id)
        .copied()
        .unwrap_or(0);
    if current_version != version {
        log::debug!(
            "[Sync] Skipping re-push for team {}: version changed {} -> {}",
            team_id,
            version,
            current_version
        );
        return;
    }

    let msg = SyncMessage::new(blob, version);

    let Ok(payload) = serde_json::to_vec(&msg) else {
        log::warn!(
            "[Sync] Failed to serialize re-push message for team {}",
            team_id
        );
        return;
    };

    let payload_len = payload.len();
    if let Err(e) = sender.broadcast(Bytes::from(payload)).await {
        log::warn!("[Sync] Re-push failed for team {}: {}", team_id, e);
    } else {
        log::info!(
            "[Sync] Re-pushed blob v{} for team {} ({} bytes)",
            version,
            team_id,
            payload_len
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::teams::envelope::{DecryptedTeam, TeamPayload};
    use crate::domain::teams::model::{TeamMember, TeamRole};

    const SELF_PK: &str = "age1self";
    const OTHER_PK: &str = "age1other";

    fn member(public_key: &str) -> TeamMember {
        TeamMember {
            public_key: public_key.to_string(),
            name: "n".to_string(),
            role: TeamRole::Member,
            added_at: "2025-01-01T00:00:00Z".to_string(),
        }
    }

    fn decrypted(version: u64, member_pks: &[&str]) -> DecryptedTeam {
        DecryptedTeam {
            payload: TeamPayload {
                name: "T".to_string(),
                description: None,
                topic_id: None,
                integrations: vec![],
                servers: vec![],
                members: member_pks.iter().map(|pk| member(pk)).collect(),
            },
            is_admin: false,
            version,
            team_verifying_key: "vk".to_string(),
            team_signing_key: None,
            key_chain: vec![],
        }
    }

    /// SECURITY: an undecryptable frame is fully attacker-controlled (its `blob`
    /// and `version` are outside the signed envelope) and must NEVER trigger
    /// eviction — otherwise a forged message deletes the whole team.
    #[test]
    fn undecryptable_frame_is_ignored_never_evicts() {
        let forged = Err(TeamError::Crypto("not even valid json".into()));
        assert!(matches!(
            classify_remote_frame(u64::MAX, forged, SELF_PK),
            RemoteFrame::Ignore
        ));
    }

    /// A signature/key-chain failure is also unauthenticated → ignore.
    #[test]
    fn signature_invalid_frame_is_ignored() {
        let bad = Err(TeamError::SignatureInvalid("forged chain".into()));
        assert!(matches!(
            classify_remote_frame(10, bad, SELF_PK),
            RemoteFrame::Ignore
        ));
    }

    /// SECURITY: the signed version is authoritative. A wire version that
    /// disagrees with the signed one signals replay/tampering → ignore, so an
    /// inflated wire version cannot wedge sync.
    #[test]
    fn wire_version_mismatch_is_ignored() {
        let authentic = Ok(decrypted(5, &[SELF_PK, OTHER_PK]));
        assert!(matches!(
            classify_remote_frame(1000, authentic, SELF_PK),
            RemoteFrame::Ignore
        ));
    }

    /// Eviction is derived only from an authenticated blob whose verified member
    /// set no longer contains our own age public key.
    #[test]
    fn authenticated_removal_evicts() {
        let authentic = Ok(decrypted(5, &[OTHER_PK]));
        assert!(matches!(
            classify_remote_frame(5, authentic, SELF_PK),
            RemoteFrame::Evicted
        ));
    }

    /// An authenticated, version-consistent frame for a current member proceeds.
    #[test]
    fn authenticated_consistent_frame_is_accepted() {
        let authentic = Ok(decrypted(5, &[SELF_PK, OTHER_PK]));
        assert!(matches!(
            classify_remote_frame(5, authentic, SELF_PK),
            RemoteFrame::Accept(_)
        ));
    }

    /// End-to-end: a real tombstone built by an admin decrypts for the removed
    /// member and drives `classify_remote_frame` to an authenticated eviction.
    #[test]
    fn real_tombstone_triggers_authenticated_eviction() {
        let admin_secret = crypto::test_helpers::generate_secret_key();
        let admin_pubkey = crypto::test_helpers::get_public_key(&admin_secret);
        let removed_secret = crypto::test_helpers::generate_secret_key();
        let removed_pubkey = crypto::test_helpers::get_public_key(&removed_secret);

        let (signing_key, verifying_key) = crypto::generate_signing_keypair().unwrap();
        let vk_b64 = crypto::verifying_key_to_base64(&verifying_key);
        let key_chain = envelope::KeyChainEntry::root(vk_b64.clone());
        // Post-removal members (the removed member is absent).
        let members = vec![member(&admin_pubkey)];

        let tombstone = envelope::create_tombstone_blob(
            &removed_pubkey,
            &members,
            "T",
            &signing_key,
            &verifying_key,
            &key_chain,
            2,
        )
        .unwrap();

        let decrypt_result =
            envelope::decrypt_team_blob(&tombstone, &removed_secret, Some(&vk_b64));
        assert!(matches!(
            classify_remote_frame(2, decrypt_result, &removed_pubkey),
            RemoteFrame::Evicted
        ));
    }
}
