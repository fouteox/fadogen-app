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

mod announcements;
mod subscriptions;

use iroh::{Endpoint, Watcher};
use sqlx::SqlitePool;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;

use crate::shared::event_emitter::EventEmitter;
use crate::shared::events as typed_events;

use self::blob_transfer::{BlobServer, PublishedBlobs};
use self::state::SyncState;
use crate::domain::teams::error::{Result, TeamError};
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
