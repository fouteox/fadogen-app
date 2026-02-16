//! P2P team synchronization via iroh + iroh-gossip.

mod listener;
pub mod peers;
pub mod protocol;
pub mod state;
pub mod transport;

use bytes::Bytes;
use iroh::{EndpointAddr, EndpointId};
use iroh_gossip::proto::TopicId;
use sqlx::SqlitePool;
use std::collections::HashMap;
use std::sync::Arc;
use tauri::{AppHandle, Emitter};
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;

use self::peers::PeerRepository;
use self::protocol::SyncMessage;
use self::state::{SyncState, TeamTopicHandle};
use crate::error::{AppError, Result};

/// Generates a new random topic ID (32 bytes, hex-encoded).
pub fn generate_topic_id() -> Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes)
        .map_err(|e| AppError::Sync(format!("RNG failed: {}", e)))?;
    Ok(hex::encode(bytes))
}

/// Initializes the P2P sync layer.
pub async fn start_sync(app: AppHandle) -> Result<SyncState> {
    let secret_key = transport::get_or_create_secret_key()?;
    let (endpoint, gossip, router, invite_handler, memory_lookup) =
        transport::spawn_transport(secret_key, app).await?;

    Ok(SyncState {
        endpoint,
        gossip,
        router,
        memory_lookup,
        topics: Arc::new(RwLock::new(HashMap::new())),
        blob_versions: Arc::new(RwLock::new(HashMap::new())),
        invite: invite_handler,
        cancel: CancellationToken::new(),
    })
}

/// Bootstraps P2P sync: starts the transport layer, subscribes to all existing team topics,
/// and announces current blobs to peers. Stores the resulting `SyncState` in the shared slot.
pub async fn initialize_sync(
    app: AppHandle,
    pool: SqlitePool,
    sync_slot: Arc<RwLock<Option<SyncState>>>,
) {
    let sync = match start_sync(app.clone()).await {
        Ok(s) => s,
        Err(e) => {
            log::error!("[Sync] Failed to start sync: {}", e);
            return;
        }
    };

    let secret_key = match crate::domain::identity::service::get_private_key() {
        Ok(Some(k)) => k,
        Ok(None) => {
            log::info!("[Sync] No identity key yet, skipping team subscriptions");
            *sync_slot.write().await = Some(sync);
            let _ = app.emit("sync:ready", ());
            return;
        }
        Err(e) => {
            log::error!("[Sync] Failed to get identity key: {}", e);
            return;
        }
    };

    let peer_repo = PeerRepository::new(pool.clone());
    match peer_repo.prune_stale_peers(30).await {
        Ok(0) => {}
        Ok(n) => log::info!("[Sync] Pruned {} stale peer(s)", n),
        Err(e) => log::warn!("[Sync] Failed to prune stale peers: {}", e),
    }

    let service = crate::domain::teams::service::TeamService::new(pool.clone());
    let teams_with_topic = match service.get_all_with_topic().await {
        Ok(t) => t,
        Err(e) => {
            log::error!("[Sync] Failed to load teams for sync: {}", e);
            Vec::new()
        }
    };

    for info in &teams_with_topic {
        sync.set_blob_version(&info.team_id, info.version).await;
    }

    for info in &teams_with_topic {
        if let Err(e) = sync
            .subscribe_team(&app, &pool, &info.team_id, &info.topic_id, &secret_key)
            .await
        {
            log::warn!("[Sync] Failed to subscribe team {}: {}", info.team_id, e);
        }
    }

    sync.announce_current_blobs(&teams_with_topic).await;

    log::info!(
        "[Sync] Started with {} team subscriptions",
        teams_with_topic.len()
    );

    *sync_slot.write().await = Some(sync);
    let _ = app.emit("sync:ready", ());
}

impl SyncState {
    /// Subscribes to a team's gossip topic.
    pub async fn subscribe_team(
        &self,
        app: &AppHandle,
        pool: &SqlitePool,
        team_id: &str,
        topic_id_hex: &str,
        secret_key: &str,
    ) -> Result<()> {
        let topic_bytes: [u8; 32] = hex::decode(topic_id_hex)
            .map_err(|e| AppError::Sync(format!("Invalid topic_id hex: {}", e)))?
            .try_into()
            .map_err(|_| AppError::Sync("topic_id must be 32 bytes".into()))?;
        let topic_id = TopicId::from(topic_bytes);

        // Get bootstrap peers from DB and register them in the MemoryLookup
        // so iroh can resolve their relay URLs when dialing.
        let peer_repo = PeerRepository::new(pool.clone());
        let peers = peer_repo.get_peers(team_id).await?;
        let bootstrap: Vec<EndpointId> = peers
            .iter()
            .filter_map(|p| {
                let id: EndpointId = p.node_id.parse().ok()?;
                let mut addr = EndpointAddr::new(id);
                if let Some(ref url) = p.relay_url {
                    if let Ok(relay) = url.parse() {
                        addr = addr.with_relay_url(relay);
                    }
                }
                self.memory_lookup.add_endpoint_info(addr);
                Some(id)
            })
            .collect();

        log::info!(
            "[Sync] Subscribing team {} to topic {} with {} bootstrap peers (of {} known)",
            team_id,
            topic_id_hex,
            bootstrap.len(),
            peers.len()
        );

        let topic = self
            .gossip
            .subscribe_with_opts(
                topic_id,
                iroh_gossip::api::JoinOptions::with_bootstrap(bootstrap),
            )
            .await
            .map_err(|e| AppError::Sync(format!("Failed to subscribe: {}", e)))?;

        // Split topic into sender (clonable) and receiver (for listener)
        let (sender, receiver) = topic.split();
        let sender_for_listener = sender.clone();

        // Spawn the listener task with a shared cancel token
        let child_cancel = self.cancel.child_token();
        let team_repo = crate::domain::teams::repository::TeamRepository::new(pool.clone());
        listener::spawn_team_listener(listener::ListenerContext {
            app: app.clone(),
            endpoint: self.endpoint.clone(),
            team_repo,
            peer_repo,
            team_id: team_id.to_string(),
            secret_key: secret_key.to_string(),
            blob_versions: self.blob_versions.clone(),
            sender: sender_for_listener,
            receiver,
            cancel: child_cancel.clone(),
        });

        // Store the sender handle with its cancellation token
        self.topics.write().await.insert(
            team_id.to_string(),
            TeamTopicHandle { sender, cancel: child_cancel },
        );

        Ok(())
    }

    /// Broadcasts a blob update to all peers in a team's gossip topic.
    pub async fn broadcast_blob(
        &self,
        team_id: &str,
        blob_content: &str,
        version: u64,
    ) -> Result<()> {
        let sender = {
            let topics = self.topics.read().await;
            let handle = topics
                .get(team_id)
                .ok_or_else(|| AppError::Sync(format!("Team {} not subscribed", team_id)))?;
            handle.sender.clone()
        };

        let msg = SyncMessage::new(blob_content.to_string(), version);

        let payload = serde_json::to_vec(&msg)
            .map_err(|e| AppError::Sync(format!("Failed to serialize: {}", e)))?;

        sender
            .broadcast(Bytes::from(payload))
            .await
            .map_err(|e| AppError::Sync(format!("Broadcast failed: {}", e)))?;

        self.blob_versions
            .write()
            .await
            .insert(team_id.to_string(), version);

        log::info!(
            "[Sync] Broadcast blob v{} for team {} ({} bytes)",
            version,
            team_id,
            blob_content.len()
        );

        Ok(())
    }

    /// Announces current blobs to peers for all subscribed teams.
    /// Called once at startup after all gossip subscriptions are established.
    pub async fn announce_current_blobs(
        &self,
        teams: &[crate::domain::teams::service::TeamSyncInfo],
    ) {
        let mut count = 0;
        for team in teams {
            match self.broadcast_blob(&team.team_id, &team.encrypted_blob, team.version).await {
                Ok(()) => count += 1,
                Err(e) => log::warn!(
                    "[Sync] Startup announce failed for team {}: {}",
                    team.team_id, e
                ),
            }
        }
        if count > 0 {
            log::info!("[Sync] Announced {} team blob(s) to peers at startup", count);
        }
    }

    /// Registers a new team in the sync layer: sets the initial blob version and subscribes to gossip.
    pub async fn subscribe_new_team(
        &self,
        app: &AppHandle,
        pool: &SqlitePool,
        team_id: &str,
        topic_id: &str,
        version: u64,
        secret_key: &str,
    ) -> Result<()> {
        self.blob_versions
            .write()
            .await
            .insert(team_id.to_string(), version);
        self.subscribe_team(app, pool, team_id, topic_id, secret_key).await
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

    /// Shuts down the entire sync layer.
    pub async fn stop(&self) -> Result<()> {
        // Cancel all listener tasks
        self.cancel.cancel();

        // Drop all topic handles (dropping GossipSender leaves each topic)
        self.topics.write().await.drain();

        // Shutdown router
        if let Err(e) = self.router.shutdown().await {
            log::warn!("[Sync] Router shutdown error: {}", e);
        }

        log::info!("[Sync] Sync layer stopped");
        Ok(())
    }
}
