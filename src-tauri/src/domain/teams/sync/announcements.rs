//! Publication of signed team blobs and member removals.
use super::{blob_transfer, state::SyncState};
use crate::domain::teams::{
    error::{Result, TeamError},
    service::{TeamService, TeamSyncInfo},
};

impl SyncState {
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

        let signer = TeamService::signing_keypair_from_secret(secret_key)?;
        let announced = self
            .announcer(team_id, &sender, &signer)
            .publish(blob_content, version)
            .await?;
        if !announced {
            log::debug!("[Sync] Skipped announcing a blob of team {team_id} replaced meanwhile");
            return Ok(false);
        }

        log::info!("[Sync] Announced blob for team {team_id}");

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
        let signer = TeamService::signing_keypair_from_secret(secret_key)?;
        self.announcer(team_id, &sender, &signer)
            .publish_tombstone(tombstone, version, recipient_signing_identity)
            .await
    }

    /// Announces again the removal tombstones of `team_id` within their retention, for the
    /// neighbors connected already, signed by the member whose age key is `secret_key`.
    pub async fn announce_tombstones(&self, team_id: &str, secret_key: &str) -> Result<()> {
        let sender = self.team_sender(team_id).await?;
        let signer = TeamService::signing_keypair_from_secret(secret_key)?;
        self.announcer(team_id, &sender, &signer)
            .announce_tombstones()
            .await
    }

    /// Announces blobs on the topic of `team_id`, through its gossip `sender`, as this
    /// device of the member signing with `signer`.
    pub(super) fn announcer<'a>(
        &'a self,
        team_id: &'a str,
        sender: &'a iroh_gossip::GossipSender,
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
    pub(super) async fn team_sender(&self, team_id: &str) -> Result<iroh_gossip::GossipSender> {
        let topics = self.topics.read().await;
        let handle = topics
            .get(team_id)
            .ok_or_else(|| TeamError::Sync(format!("Team {} not subscribed", team_id)))?;
        Ok(handle.sender.clone())
    }

    /// Announces current blobs to peers for all subscribed teams, signed by the member
    /// whose age key is `secret_key`.
    /// Called once at startup after all gossip subscriptions are established.
    pub async fn announce_current_blobs(&self, teams: &[TeamSyncInfo], secret_key: &str) {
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
}
