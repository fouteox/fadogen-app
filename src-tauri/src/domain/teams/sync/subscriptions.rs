//! Team membership and gossip subscription lifetime.
use super::{
    listener,
    peers::PeerRepository,
    personal,
    state::{SyncState, TeamTopicHandle},
};
use crate::domain::teams::{
    error::{Result, TeamError},
    repository::TeamRepository,
};
use crate::shared::event_emitter::EventEmitter;
use iroh_gossip::TopicId;
use sqlx::SqlitePool;

/// Subscribes to a team's gossip topic and spawns the listener task.
///
/// Shared logic used by both `SyncState::subscribe_team` (normal flow)
/// and personal blob reconciliation (new team discovered from another device).
pub(super) async fn subscribe_team_gossip(
    res: &personal::GossipResources,
    pool: &SqlitePool,
    emitter: &EventEmitter,
    team_id: &str,
    topic_id_hex: &str,
    secret_key: &str,
) -> Result<()> {
    if res.topics.read().await.contains_key(team_id) {
        return Ok(());
    }

    let topic_bytes: [u8; 32] = hex::decode(topic_id_hex)
        .map_err(|e| TeamError::Sync(format!("Invalid topic_id hex: {}", e)))?
        .try_into()
        .map_err(|_| TeamError::Sync("topic_id must be 32 bytes".into()))?;
    let topic_id = TopicId::from(topic_bytes);

    let peer_repo = PeerRepository::new(pool.clone());
    // Seed own device as a team peer so exports contain at least one reachable peer
    if let Err(e) = peer_repo.upsert_peer(team_id, &res.own_node_id).await {
        log::warn!(
            "[Sync] Failed to seed own node as team peer for {}: {}",
            team_id,
            e
        );
    }
    let peers = peer_repo.get_peers(team_id).await?;
    let bootstrap =
        super::peers::bootstrap(peers.iter().map(|p| p.node_id.as_str()), &res.own_node_id);

    log::info!(
        "[Sync] Subscribing team {} to topic {} with {} bootstrap peers (of {} known)",
        team_id,
        topic_id_hex,
        bootstrap.len(),
        peers.len()
    );

    let topic = res
        .gossip
        .subscribe_with_opts(
            topic_id,
            iroh_gossip::JoinOptions::with_bootstrap(bootstrap),
        )
        .await
        .map_err(|e| TeamError::Sync(format!("Failed to subscribe: {}", e)))?;

    let (sender, receiver) = topic.split();
    let child_cancel = res.parent_cancel.child_token();

    // Claim the slot atomically. The fast-path check above ran under a read guard
    // that was dropped before the `gossip.subscribe` await, so a concurrent caller
    // for the same team could have subscribed in the meantime. Re-check under the
    // write guard: if it won, abandon this subscription (drop sender/receiver)
    // instead of overwriting its handle and orphaning its listener's cancellation
    // token. The spawn + insert run under this one guard with no await held.
    let mut topics = res.topics.write().await;
    if topics.contains_key(team_id) {
        return Ok(());
    }

    let team_repo = TeamRepository::new(pool.clone());
    listener::spawn_team_listener(listener::ListenerContext {
        emitter: emitter.clone(),
        endpoint: res.endpoint.clone(),
        published: res.published.clone(),
        fetch_gate: res.fetch_gate.clone(),
        announcement_sequence: res.announcement_sequence.clone(),
        team_repo,
        peer_repo,
        team_id: team_id.to_string(),
        secret_key: secret_key.to_string(),
        blob_versions: res.blob_versions.clone(),
        sender: sender.clone(),
        receiver,
        cancel: child_cancel.clone(),
        topics: res.topics.clone(),
    });

    topics.insert(
        team_id.to_string(),
        TeamTopicHandle {
            sender,
            cancel: child_cancel,
        },
    );

    Ok(())
}

impl SyncState {
    /// Subscribes to all teams found in the database and announces their current blobs.
    pub async fn subscribe_all_teams(
        &self,
        emitter: &EventEmitter,
        pool: &SqlitePool,
        secret_key: &str,
    ) -> Result<()> {
        let service = crate::domain::teams::service::TeamService::with_key(
            pool.clone(),
            secret_key.to_string(),
        );

        // Hard-purge soft-evicted teams whose recovery window elapsed BEFORE we
        // re-subscribe, so a genuinely-evicted team is not resurrected as a live topic.
        // In-grace evictions keep their (still-decryptable) blob and are re-subscribed
        // below, their only channel to recover from the survivor's branch.
        let team_repo = TeamRepository::new(pool.clone());
        let cutoff = listener::eviction_purge_cutoff();
        match team_repo.evicted_before(&cutoff).await {
            Ok(expired) => {
                for id in expired {
                    if let Err(e) = team_repo.delete(&id).await {
                        log::error!("[Sync] Failed to purge expired evicted team {}: {}", id, e);
                    } else {
                        log::info!("[Sync] Purged team {} at startup, grace window elapsed", id);
                    }
                }
            }
            Err(e) => log::warn!("[Sync] Failed to sweep expired evictions at startup: {}", e),
        }

        let teams = service.get_all_with_topic().await?;

        for info in &teams {
            self.record_signed_version(&info.team_id, &info.encrypted_blob, info.version)
                .await;
            if let Err(e) = self
                .subscribe_team(emitter, pool, &info.team_id, &info.topic_id, secret_key)
                .await
            {
                log::warn!("[Sync] Failed to subscribe team {}: {}", info.team_id, e);
            }
        }

        self.announce_current_blobs(&teams, secret_key).await;
        log::info!("[Sync] Subscribed to {} team(s)", teams.len());
        Ok(())
    }

    /// Subscribes to a team's gossip topic.
    pub async fn subscribe_team(
        &self,
        emitter: &EventEmitter,
        pool: &SqlitePool,
        team_id: &str,
        topic_id_hex: &str,
        secret_key: &str,
    ) -> Result<()> {
        subscribe_team_gossip(
            &self.gossip_resources(),
            pool,
            emitter,
            team_id,
            topic_id_hex,
            secret_key,
        )
        .await
    }

    /// Records that `blob`, the stored blob of `team_id`, signs `version`, which the
    /// re-announcements of that blob carry.
    async fn record_signed_version(&self, team_id: &str, blob: &str, version: u64) {
        self.blob_versions
            .write()
            .await
            .entry(team_id.to_string())
            .or_default()
            .record(
                crate::domain::teams::crypto::sha256_hex(blob.as_bytes()),
                version,
            );
    }

    /// Subscribes to a new team's gossip topic and broadcasts the personal blob.
    /// Called after creating or joining a team, whose stored blob signs `version`.
    pub async fn on_team_joined(
        &self,
        emitter: &EventEmitter,
        pool: &SqlitePool,
        team_id: &str,
        topic_id: &str,
        version: u64,
        secret_key: &str,
    ) -> Result<()> {
        let blob = TeamRepository::new(pool.clone())
            .get_blob(team_id)
            .await?
            .ok_or_else(|| TeamError::NotFound(team_id.to_string()))?;
        self.record_signed_version(team_id, &blob, version).await;
        self.subscribe_team(emitter, pool, team_id, topic_id, secret_key)
            .await?;
        if let Err(e) = self.broadcast_personal_blob(pool, secret_key).await {
            log::warn!(
                "[Sync] Failed to broadcast personal blob after joining {}: {}",
                team_id,
                e
            );
        }
        Ok(())
    }

    /// Unsubscribes from a team's gossip topic and broadcasts the personal blob.
    /// Called after deleting or leaving a team.
    pub async fn on_team_left(
        &self,
        pool: &SqlitePool,
        team_id: &str,
        secret_key: &str,
    ) -> Result<()> {
        self.unsubscribe_team(team_id).await?;
        if let Err(e) = self.broadcast_personal_blob(pool, secret_key).await {
            log::warn!(
                "[Sync] Failed to broadcast personal blob after leaving {}: {}",
                team_id,
                e
            );
        }
        Ok(())
    }

    /// Unsubscribes from a team's gossip topic, cancels the listener task,
    /// and cleans up the blob version cache.
    pub async fn unsubscribe_team(&self, team_id: &str) -> Result<()> {
        if let Some(handle) = self.topics.write().await.remove(team_id) {
            handle.cancel.cancel();
            // Dropping the GossipSender leaves the topic
            log::info!("[Sync] Unsubscribed team {}", team_id);
        }
        self.blob_versions.write().await.remove(team_id);
        Ok(())
    }
}
