//! Device subscription and publication of local changes.
use super::super::{
    peers::{PeerRepository, PersonalPeerRepository, bootstrap},
    state::{PersonalTopicHandle, SyncState},
};
use super::{PersonalListenerContext, personal_message, spawn_personal_listener};
use crate::domain::teams::{
    error::{Result, TeamError},
    repository::TeamRepository,
};
use crate::shared::event_emitter::EventEmitter;
use sqlx::SqlitePool;

impl SyncState {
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
        let topic_id = iroh_gossip::TopicId::from(topic_bytes);

        let own_node_id = self.endpoint.id().to_string();

        let peer_repo = PersonalPeerRepository::new(pool.clone());
        // Always persist own NodeId so it appears in personal blob exports,
        // including when the identity is created after app startup.
        peer_repo.upsert(&own_node_id).await?;

        let device_ids = peer_repo.node_ids().await?;
        let version: u64 =
            crate::domain::settings::repository::get_personal_blob_version(pool).await?;

        *self.personal_version.write().await = version;

        log::info!(
            "[Sync] Personal topic init: version={}, devices={}",
            version,
            device_ids.len()
        );

        let bootstrap = bootstrap(device_ids.iter().map(String::as_str), &own_node_id);
        log::info!(
            "[Sync] Subscribing personal topic with {} bootstrap peers",
            bootstrap.len()
        );
        let topic = self
            .gossip
            .subscribe_with_opts(
                topic_id,
                iroh_gossip::JoinOptions::with_bootstrap(bootstrap),
            )
            .await
            .map_err(|e| TeamError::Sync(format!("Personal topic subscribe failed: {e}")))?;

        let (sender, receiver) = topic.split();
        let child_cancel = self.cancel.child_token();

        spawn_personal_listener(PersonalListenerContext {
            emitter: emitter.clone(),
            pool: pool.clone(),
            personal_peer_repo: peer_repo,
            team_repo: TeamRepository::new(pool.clone()),
            peer_repo: PeerRepository::new(pool.clone()),
            secret_key: secret_key.to_string(),
            own_node_id,
            personal_sender: sender.clone(),
            receiver,
            cancel: child_cancel.clone(),
            personal_version: self.personal_version.clone(),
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

        // Serialize publishers with incoming snapshots until the new version is durable.
        let mut version = self.personal_version.write().await;
        let new_version = crate::domain::settings::repository::next_personal_version(*version)?;

        let own_node_id = self.endpoint.id().to_string();
        let (payload, wire) =
            personal_message(pool, secret_key, &own_node_id, new_version, &handle.sender).await?;
        PersonalPeerRepository::new(pool.clone())
            .record_publication(&own_node_id, new_version)
            .await?;
        *version = new_version;
        drop(version);

        handle
            .sender
            .broadcast(wire)
            .await
            .map_err(|e| TeamError::Sync(format!("Personal broadcast failed: {e}")))?;

        log::info!(
            "[Sync] Broadcast personal blob v{} ({} team(s), {} device(s))",
            new_version,
            payload.teams.len(),
            payload.device_node_ids.len()
        );
        Ok(())
    }
}
