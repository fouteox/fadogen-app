//! P2P team synchronization via iroh + iroh-gossip.

pub mod announcement_sequence;
pub mod blob_transfer;
pub mod fetch_gate;
mod fetch_queue;
mod listener;
pub mod peers;
pub mod personal;
pub mod protocol;
pub mod state;
pub mod transport;

use bytes::Bytes;
use iroh::{Endpoint, EndpointId, Watcher};
use iroh_gossip::proto::TopicId;
use sqlx::SqlitePool;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;

use crate::shared::event_emitter::EventEmitter;
use crate::shared::events as typed_events;

use self::blob_transfer::{BlobServer, PublishedBlobs};
use self::listener::ListenerContext;
use self::peers::{PeerRepository, PersonalPeerRepository};
use self::state::{PersonalTopicHandle, SyncState, TeamTopicHandle};
use crate::domain::teams::error::{Result, TeamError};
use crate::domain::teams::repository::TeamRepository;
use crate::shared::constants::events;

const JITTER_BASE_MS: u64 = 50;
const JITTER_RANGE_MS: u64 = 150;

/// Sleeps for a short random duration to avoid thundering-herd on simultaneous peer reconnects.
pub(super) async fn sleep_jitter() {
    let ms = JITTER_BASE_MS + u64::from(fastrand::u8(..)) * JITTER_RANGE_MS / 255;
    tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
}

/// Generates a new random topic ID (32 bytes, hex-encoded).
pub fn generate_topic_id() -> Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| TeamError::Sync(format!("RNG failed: {}", e)))?;
    Ok(hex::encode(bytes))
}

/// Initializes the P2P sync layer. `pool` holds the team blobs this device serves.
pub async fn start_sync(emitter: EventEmitter, pool: SqlitePool) -> Result<SyncState> {
    let secret_key = transport::get_or_create_secret_key().await?;
    let published = PublishedBlobs::default();
    if let Err(e) = published.load_tombstones(&pool).await {
        log::warn!("[Sync] Failed to load the removal tombstones this device serves: {e}");
    }
    let announcement_sequence =
        Arc::new(announcement_sequence::AnnouncementSequence::load(pool.clone()).await?);
    let blob_server = BlobServer::new(published.clone(), pool);
    let (endpoint, gossip, router, invite_handler) =
        transport::spawn_transport(secret_key, emitter, blob_server).await?;

    Ok(SyncState {
        endpoint,
        gossip,
        router,
        published,
        fetch_gate: Arc::default(),
        announcement_sequence,
        topics: Arc::new(RwLock::new(HashMap::new())),
        blob_versions: Arc::new(RwLock::new(HashMap::new())),
        invite: invite_handler,
        cancel: CancellationToken::new(),
        personal_topic: Arc::new(RwLock::new(None)),
        personal_version: Arc::new(RwLock::new(0)),
        known_device_ids: Arc::new(RwLock::new(Vec::new())),
    })
}

/// Bootstraps P2P sync: starts the transport layer, subscribes to all existing team topics,
/// and announces current blobs to peers. Stores the resulting `SyncState` in the shared slot.
pub async fn initialize_sync(
    emitter: EventEmitter,
    pool: SqlitePool,
    sync_slot: Arc<RwLock<Option<SyncState>>>,
) {
    let sync = match start_sync(emitter.clone(), pool.clone()).await {
        Ok(s) => s,
        Err(e) => {
            log::error!("[Sync] Failed to start sync: {}", e);
            return;
        }
    };

    log::info!("[Sync] Own identity: NodeId={}", sync.endpoint.id());

    // Track relay connectivity and surface it to the UI as it changes, instead
    // of reading the relay once at startup.
    spawn_connectivity_watcher(
        sync.endpoint.clone(),
        emitter.clone(),
        sync.cancel.child_token(),
    );

    let secret_key = match crate::domain::identity::service::get_private_key() {
        Ok(Some(k)) => k,
        Ok(None) => {
            log::info!("[Sync] No identity key yet, skipping team subscriptions");
            store_sync(&sync_slot, sync, &pool, None).await;
            emitter.emit_serialized(events::SYNC_READY, &typed_events::SyncReady);
            return;
        }
        Err(e) => {
            log::error!("[Sync] Failed to get identity key: {}", e);
            return;
        }
    };

    if let Err(e) = sync.subscribe_all_teams(&emitter, &pool, &secret_key).await {
        log::error!("[Sync] Failed to subscribe teams: {}", e);
    }

    if let Err(e) = sync
        .subscribe_personal_topic(&emitter, &pool, &secret_key)
        .await
    {
        log::error!("[Sync] Failed to subscribe personal topic: {}", e);
    }

    store_sync(&sync_slot, sync, &pool, Some(&secret_key)).await;
    emitter.emit_serialized(events::SYNC_READY, &typed_events::SyncReady);
}

/// Makes `sync` available in `sync_slot`. A removal made while sync started recorded its
/// tombstone but found no sync to publish it through, so the tombstones are loaded again
/// under the write lock, which a command publishing one waits for, and those the load adds
/// are announced to the neighbors connected already when `secret_key` signs for this
/// device. A load that fails is tried again in the background until it succeeds or sync
/// stops, since nothing else loads the recorded tombstones before a restart.
async fn store_sync(
    sync_slot: &Arc<RwLock<Option<SyncState>>>,
    sync: SyncState,
    pool: &SqlitePool,
    secret_key: Option<&str>,
) {
    let published = sync.published.clone();
    let cancel = sync.cancel.child_token();
    let mut slot = sync_slot.write().await;
    let loaded = published.load_tombstones(pool).await;
    *slot = Some(sync);
    let slot = slot.downgrade();
    match loaded {
        Ok(added) => announce_tombstones_of(slot.as_ref(), &added, secret_key).await,
        Err(e) => {
            log::warn!("[Sync] Failed to load the removal tombstones this device serves: {e}");
            drop(slot);
            tokio::spawn(keep_loading_tombstones(
                published,
                pool.clone(),
                Arc::clone(sync_slot),
                secret_key.map(str::to_string),
                cancel,
            ));
        }
    }
}

/// Loads the removal tombstones this device recorded into `published` as [`until_loaded`]
/// schedules it, until a load succeeds or `cancel` fires, and announces those of the teams
/// the load adds. A load runs without the sync lock, which commands wait for, since one
/// that fails may have waited on a busy database; it restores the order of removals by
/// itself.
async fn keep_loading_tombstones(
    published: PublishedBlobs,
    pool: SqlitePool,
    sync_slot: Arc<RwLock<Option<SyncState>>>,
    secret_key: Option<String>,
    cancel: CancellationToken,
) {
    until_loaded(&cancel, || {
        let (published, pool, sync_slot, secret_key) = (
            published.clone(),
            pool.clone(),
            Arc::clone(&sync_slot),
            secret_key.clone(),
        );
        async move {
            match published.load_tombstones(&pool).await {
                Ok(added) => {
                    let slot = sync_slot.read().await;
                    announce_tombstones_of(slot.as_ref(), &added, secret_key.as_deref()).await;
                    true
                }
                Err(e) => {
                    log::warn!(
                        "[Sync] Failed to load the removal tombstones this device serves: {e}"
                    );
                    false
                }
            }
        }
    })
    .await;
}

/// Announces the removal tombstones of the teams in `added` to the neighbors connected
/// already, when `sync` runs and `secret_key` signs for this device.
async fn announce_tombstones_of(
    sync: Option<&SyncState>,
    added: &[String],
    secret_key: Option<&str>,
) {
    let (Some(sync), Some(secret_key)) = (sync, secret_key) else {
        return;
    };
    for team_id in added {
        if let Err(e) = sync.announce_tombstones(team_id, secret_key).await {
            log::warn!("[Sync] Failed to announce the removal tombstones of team {team_id}: {e}");
        }
    }
}

/// First delay before loading the recorded tombstones again after a failed load, doubled
/// after each failure up to [`TOMBSTONE_RELOAD_MAX_DELAY`].
const TOMBSTONE_RELOAD_DELAY: std::time::Duration = std::time::Duration::from_secs(1);

/// Longest delay between two loads of the recorded tombstones.
const TOMBSTONE_RELOAD_MAX_DELAY: std::time::Duration = std::time::Duration::from_secs(5 * 60);

/// Runs `load` after [`TOMBSTONE_RELOAD_DELAY`], then again after a delay doubling up to
/// [`TOMBSTONE_RELOAD_MAX_DELAY`] while it fails, until it succeeds or `cancel` fires.
async fn until_loaded<F, Fut>(cancel: &CancellationToken, mut load: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let mut delay = TOMBSTONE_RELOAD_DELAY;
    loop {
        tokio::select! {
            () = cancel.cancelled() => return,
            () = tokio::time::sleep(delay) => {}
        }
        if load().await {
            return;
        }
        delay = (delay * 2).min(TOMBSTONE_RELOAD_MAX_DELAY);
    }
}

/// Watches the endpoint's home-relay connection status and emits a
/// `sync:connectivity` event whenever the online state or active relay changes.
/// Runs until the sync layer is cancelled or the endpoint is fully dropped.
fn spawn_connectivity_watcher(
    endpoint: Endpoint,
    emitter: EventEmitter,
    cancel: CancellationToken,
) {
    tokio::spawn(async move {
        let mut watcher = endpoint.home_relay_status();
        let mut last: Option<(bool, Option<String>)> = None;

        loop {
            let statuses = watcher.get();
            let active = statuses.iter().find(|s| s.is_connected());
            let online = active.is_some();
            let relay_url = active.map(|s| s.url().to_string());

            let current = (online, relay_url.clone());
            if last.as_ref() != Some(&current) {
                log::info!(
                    "[Sync] Connectivity changed: online={}, relay={:?}",
                    online,
                    relay_url
                );
                emitter.emit_serialized(
                    events::SYNC_CONNECTIVITY,
                    &typed_events::SyncConnectivity { online, relay_url },
                );
                last = Some(current);
            }

            tokio::select! {
                _ = cancel.cancelled() => break,
                res = watcher.updated() => {
                    if res.is_err() {
                        // Last endpoint clone dropped: nothing left to watch.
                        break;
                    }
                }
            }
        }

        log::debug!("[Sync] Connectivity watcher stopped");
    });
}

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
    let bootstrap: Vec<EndpointId> = peers
        .iter()
        .filter(|p| p.node_id != res.own_node_id)
        .filter_map(|p| p.node_id.parse().ok())
        .collect();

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
            iroh_gossip::api::JoinOptions::with_bootstrap(bootstrap),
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

    let team_repo = crate::domain::teams::repository::TeamRepository::new(pool.clone());
    listener::spawn_team_listener(ListenerContext {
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
    fn gossip_resources(&self) -> personal::GossipResources {
        personal::GossipResources {
            gossip: self.gossip.clone(),
            endpoint: self.endpoint.clone(),
            published: self.published.clone(),
            fetch_gate: self.fetch_gate.clone(),
            announcement_sequence: self.announcement_sequence.clone(),
            topics: self.topics.clone(),
            blob_versions: self.blob_versions.clone(),
            parent_cancel: self.cancel.clone(),
            own_node_id: self.endpoint.id().to_string(),
        }
    }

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
        // below — their only channel to recover from the survivor's branch.
        let team_repo = crate::domain::teams::repository::TeamRepository::new(pool.clone());
        let cutoff = listener::eviction_purge_cutoff();
        match team_repo.evicted_before(&cutoff).await {
            Ok(expired) => {
                for id in expired {
                    if let Err(e) = team_repo.delete(&id).await {
                        log::error!("[Sync] Failed to purge expired evicted team {}: {}", id, e);
                    } else {
                        log::info!(
                            "[Sync] Purged team {} at startup — grace window elapsed",
                            id
                        );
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

    /// Publishes a blob update to the peers of a team, and returns whether it did: this
    /// device serves the blob and the team's gossip topic announces it, signed by the
    /// member whose age key is `secret_key`, unless the team stores another blob by then.
    pub async fn broadcast_blob(
        &self,
        team_id: &str,
        blob_content: &str,
        version: u64,
        secret_key: &str,
    ) -> Result<bool> {
        let sender = self.team_sender(team_id).await?;

        let signer =
            crate::domain::teams::service::TeamService::signing_keypair_from_secret(secret_key)?;
        let announced = self
            .announcer(team_id, &sender, &signer)
            .publish(blob_content, version)
            .await?;
        if !announced {
            log::debug!("[Sync] Skipped announcing a blob of team {team_id} replaced meanwhile");
            return Ok(false);
        }

        log::info!(
            "[Sync] Announced blob v{} for team {} ({} bytes)",
            version,
            team_id,
            blob_content.len()
        );

        Ok(true)
    }

    /// Publishes the tombstone of a member removal to that member alone, whose signing
    /// identity is `recipient_signing_identity`. This device serves it to every device of
    /// that member until its retention ends, and announces it again, naming that member,
    /// whenever a neighbor connects. Its announcements are signed by the member whose age
    /// key is `secret_key`.
    pub async fn publish_tombstone(
        &self,
        team_id: &str,
        tombstone: &str,
        version: u64,
        recipient_signing_identity: &str,
        secret_key: &str,
    ) -> Result<()> {
        let sender = self.team_sender(team_id).await?;
        let signer =
            crate::domain::teams::service::TeamService::signing_keypair_from_secret(secret_key)?;
        self.announcer(team_id, &sender, &signer)
            .publish_tombstone(tombstone, version, recipient_signing_identity)
            .await
    }

    /// Announces again the removal tombstones of `team_id` within their retention, for the
    /// neighbors connected already, signed by the member whose age key is `secret_key`.
    pub async fn announce_tombstones(&self, team_id: &str, secret_key: &str) -> Result<()> {
        let sender = self.team_sender(team_id).await?;
        let signer =
            crate::domain::teams::service::TeamService::signing_keypair_from_secret(secret_key)?;
        self.announcer(team_id, &sender, &signer)
            .announce_tombstones()
            .await
    }

    /// Announces blobs on the topic of `team_id`, through its gossip `sender`, as this
    /// device of the member signing with `signer`.
    fn announcer<'a>(
        &'a self,
        team_id: &'a str,
        sender: &'a iroh_gossip::api::GossipSender,
        signer: &'a ed25519_dalek::SigningKey,
    ) -> blob_transfer::Announcer<'a> {
        blob_transfer::Announcer {
            team_id,
            sender,
            published: &self.published,
            provider: self.endpoint.id(),
            signer,
            sequence: &self.announcement_sequence,
            versions: &self.blob_versions,
        }
    }

    /// The gossip sender of a subscribed team.
    async fn team_sender(&self, team_id: &str) -> Result<iroh_gossip::api::GossipSender> {
        let topics = self.topics.read().await;
        let handle = topics
            .get(team_id)
            .ok_or_else(|| TeamError::Sync(format!("Team {} not subscribed", team_id)))?;
        Ok(handle.sender.clone())
    }

    /// Announces current blobs to peers for all subscribed teams, signed by the member
    /// whose age key is `secret_key`.
    /// Called once at startup after all gossip subscriptions are established.
    pub async fn announce_current_blobs(
        &self,
        teams: &[crate::domain::teams::service::TeamSyncInfo],
        secret_key: &str,
    ) {
        let mut count = 0;
        for team in teams {
            match self
                .broadcast_blob(
                    &team.team_id,
                    &team.encrypted_blob,
                    team.version,
                    secret_key,
                )
                .await
            {
                Ok(true) => count += 1,
                Ok(false) => {}
                Err(e) => log::warn!(
                    "[Sync] Startup announce failed for team {}: {}",
                    team.team_id,
                    e
                ),
            }
        }
        if count > 0 {
            log::info!(
                "[Sync] Announced {} team blob(s) to peers at startup",
                count
            );
        }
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

    /// Subscribes to the personal gossip topic for cross-device team list sync.
    ///
    /// Always subscribes, even without other known devices, so that incoming
    /// connections from newly added devices are accepted passively.
    pub async fn subscribe_personal_topic(
        &self,
        emitter: &EventEmitter,
        pool: &SqlitePool,
        secret_key: &str,
    ) -> Result<()> {
        let topic_bytes = crate::domain::identity::service::derive_personal_topic_id(secret_key)
            .map_err(|e| TeamError::Identity(e.to_string()))?;
        let topic_id = iroh_gossip::proto::TopicId::from(topic_bytes);

        let public_key = crate::domain::identity::service::derive_public_key(secret_key)
            .unwrap_or_else(|_| "<invalid key>".to_string());
        log::info!(
            "[Sync] Personal topic key: public_key={}, secret_key_len={}",
            public_key,
            secret_key.len()
        );

        let own_node_id = self.endpoint.id().to_string();

        let peer_repo = PersonalPeerRepository::new(pool.clone());
        // Always persist own NodeId so it appears in personal blob exports,
        // including when the identity is created after app startup.
        if let Err(e) = peer_repo.upsert(&own_node_id).await {
            log::warn!("[Sync] Failed to persist own node ID: {}", e);
        }
        let peers = peer_repo.get_all().await?;
        let device_ids: Vec<String> = peers.into_iter().map(|p| p.node_id).collect();

        let version: u64 = crate::domain::settings::repository::get_personal_blob_version(pool)
            .await
            .unwrap_or(0);

        *self.personal_version.write().await = version;

        *self.known_device_ids.write().await = device_ids.clone();

        log::info!(
            "[Sync] Personal topic init: version={}, devices={}",
            version,
            device_ids.len()
        );

        let bootstrap: Vec<iroh::EndpointId> = device_ids
            .iter()
            .filter(|id| id.as_str() != own_node_id)
            .filter_map(|id| id.parse().ok())
            .collect();

        log::info!(
            "[Sync] Subscribing personal topic {} with {} bootstrap peers: {:?}",
            hex::encode(topic_bytes),
            bootstrap.len(),
            device_ids
                .iter()
                .filter(|id| id.as_str() != own_node_id)
                .collect::<Vec<_>>()
        );

        let topic = self
            .gossip
            .subscribe_with_opts(
                topic_id,
                iroh_gossip::api::JoinOptions::with_bootstrap(bootstrap),
            )
            .await
            .map_err(|e| TeamError::Sync(format!("Personal topic subscribe failed: {e}")))?;

        let (sender, receiver) = topic.split();
        let child_cancel = self.cancel.child_token();

        personal::spawn_personal_listener(personal::PersonalListenerContext {
            emitter: emitter.clone(),
            pool: pool.clone(),
            personal_peer_repo: PersonalPeerRepository::new(pool.clone()),
            team_repo: TeamRepository::new(pool.clone()),
            peer_repo: PeerRepository::new(pool.clone()),
            secret_key: secret_key.to_string(),
            own_node_id: own_node_id.clone(),
            personal_sender: sender.clone(),
            receiver,
            cancel: child_cancel.clone(),
            personal_version: self.personal_version.clone(),
            known_device_ids: self.known_device_ids.clone(),
            gossip_resources: self.gossip_resources(),
            topic_id,
        });

        *self.personal_topic.write().await = Some(PersonalTopicHandle {
            sender,
            cancel: child_cancel,
        });

        Ok(())
    }

    /// Tears down the existing personal topic (if any) and re-subscribes.
    /// Used after importing a user blob to bootstrap with newly discovered peers.
    pub async fn reconnect_personal_topic(
        &self,
        emitter: &EventEmitter,
        pool: &SqlitePool,
        secret_key: &str,
    ) -> Result<()> {
        log::info!("[Sync] Tearing down personal topic for reconnect");
        if let Some(handle) = self.personal_topic.write().await.take() {
            handle.cancel.cancel();
        }
        self.subscribe_personal_topic(emitter, pool, secret_key)
            .await
    }

    /// Broadcasts the current personal blob to all devices.
    pub async fn broadcast_personal_blob(&self, pool: &SqlitePool, secret_key: &str) -> Result<()> {
        let handle_guard = self.personal_topic.read().await;

        log::info!(
            "[Sync] Broadcasting personal blob: personal_topic_active={}, current_version={}",
            handle_guard.is_some(),
            *self.personal_version.read().await
        );

        let handle = match handle_guard.as_ref() {
            Some(h) => h,
            None => {
                log::debug!("[Sync] Personal topic not active, skipping broadcast");
                return Ok(());
            }
        };

        let new_version = {
            let mut v = self.personal_version.write().await;
            *v += 1;
            *v
        };

        crate::domain::settings::repository::set_personal_blob_version(pool, new_version)
            .await
            .map_err(|e| TeamError::Sync(e.to_string()))?;

        let own_node_id = self.endpoint.id().to_string();
        let device_ids = self.known_device_ids.read().await.clone();

        let payload = personal::build_personal_payload(
            pool,
            secret_key,
            &own_node_id,
            new_version,
            &device_ids,
        )
        .await?;

        *self.known_device_ids.write().await = payload.device_node_ids.clone();

        let public_key = crate::domain::identity::service::derive_public_key(secret_key)
            .map_err(|e| TeamError::Identity(e.to_string()))?;
        let encrypted = personal::encrypt_personal_blob(&payload, &public_key)?;

        let wire = serde_json::to_vec(&encrypted)
            .map_err(|e| TeamError::Sync(format!("Serialize personal blob failed: {e}")))?;
        protocol::ensure_fits_one_frame(&wire)?;

        handle
            .sender
            .broadcast(Bytes::from(wire))
            .await
            .map_err(|e| TeamError::Sync(format!("Personal broadcast failed: {e}")))?;

        log::info!(
            "[Sync] Broadcast personal blob v{} ({} team(s), {} device(s))",
            new_version,
            payload.teams.len(),
            payload.device_node_ids.len()
        );

        let peer_repo = PersonalPeerRepository::new(pool.clone());
        if let Err(e) = peer_repo.replace_all(&payload.device_node_ids).await {
            log::warn!("[Sync] Failed to persist personal peers: {}", e);
        }

        Ok(())
    }

    /// Shuts down the entire sync layer.
    pub async fn stop(&self) -> Result<()> {
        self.cancel.cancel();
        self.topics.write().await.drain();

        if let Some(handle) = self.personal_topic.write().await.take() {
            handle.cancel.cancel();
        }

        if let Err(e) = self.router.shutdown().await {
            log::warn!("[Sync] Router shutdown error: {}", e);
        }

        log::info!("[Sync] Sync layer stopped");
        Ok(())
    }
}

/// A loopback endpoint whose peers resolve through the returned in-memory lookup.
#[cfg(test)]
pub(super) async fn loopback_endpoint() -> (Endpoint, iroh::address_lookup::memory::MemoryLookup) {
    let lookup = iroh::address_lookup::memory::MemoryLookup::new();
    let endpoint = Endpoint::builder(iroh::endpoint::presets::Minimal)
        .address_lookup(lookup.clone())
        .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>().unwrap())
        .unwrap()
        .bind()
        .await
        .unwrap();
    (endpoint, lookup)
}

#[cfg(test)]
mod integration_tests;

#[cfg(test)]
mod tombstone_reload_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    #[tokio::test(start_paused = true)]
    async fn a_failed_load_is_tried_again_after_a_growing_delay_until_it_succeeds() {
        let attempts = AtomicUsize::new(0);
        let started = tokio::time::Instant::now();
        until_loaded(&CancellationToken::new(), || {
            let attempt = attempts.fetch_add(1, Ordering::Relaxed);
            async move { attempt == 2 }
        })
        .await;
        assert_eq!(attempts.load(Ordering::Relaxed), 3);
        // One, then two, then four seconds.
        assert_eq!(started.elapsed(), Duration::from_secs(7));
    }

    #[tokio::test]
    async fn the_recorded_tombstones_load_once_the_database_answers_again() {
        use crate::domain::teams::{crypto, model::TeamRole, service::TeamService};
        let (db, secret, team, _) = crate::domain::servers::deployment::shared_tests::setup().await;
        let teams = TeamService::with_key(db.clone(), secret);
        let member_secret = crypto::test_helpers::generate_secret_key();
        let member_key = crypto::test_helpers::get_public_key(&member_secret);
        let identity = crypto::verifying_key_to_base64(
            &TeamService::signing_keypair_from_secret(&member_secret)
                .unwrap()
                .verifying_key(),
        );
        teams
            .add_member(&team, &member_key, &identity, "Member", TeamRole::Member)
            .await
            .unwrap();
        teams.remove_member(&team, &member_key).await.unwrap();
        // The table the tombstone is recorded in cannot be read when the loads start...
        sqlx::query("ALTER TABLE team_tombstones RENAME TO team_tombstones_unavailable")
            .execute(&db)
            .await
            .unwrap();
        let published = PublishedBlobs::default();
        let loads = tokio::spawn(keep_loading_tombstones(
            published.clone(),
            db.clone(),
            Arc::new(RwLock::new(None)),
            None,
            CancellationToken::new(),
        ));
        tokio::time::sleep(Duration::from_millis(1_500)).await;
        sqlx::query("ALTER TABLE team_tombstones_unavailable RENAME TO team_tombstones")
            .execute(&db)
            .await
            .unwrap();
        // ...and a later load holds it once the table is back, so the next one adds nothing.
        tokio::time::timeout(Duration::from_secs(10), loads)
            .await
            .expect("the tombstones load once the database answers")
            .unwrap();
        assert!(published.load_tombstones(&db).await.unwrap().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn stopping_sync_ends_the_loads() {
        let cancel = CancellationToken::new();
        let attempts = AtomicUsize::new(0);
        let loads = until_loaded(&cancel, || {
            attempts.fetch_add(1, Ordering::Relaxed);
            async { false }
        });
        tokio::pin!(loads);
        assert!(
            tokio::time::timeout(Duration::from_secs(10), &mut loads)
                .await
                .is_err()
        );
        cancel.cancel();
        loads.await;
        assert_eq!(attempts.load(Ordering::Relaxed), 3);
    }
}
