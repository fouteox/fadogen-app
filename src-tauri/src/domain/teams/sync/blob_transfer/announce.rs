use super::*;

impl Announcer<'_> {
    /// Announces a team blob on its topic once this device serves it, and returns whether it
    /// did. A gossip send only queues the message, so this is safe under the team blob lock;
    /// peers fetch the blob outside theirs. A blob larger than peers fetch is refused before
    /// anything is served or announced: no peer could apply it, and the caller must report
    /// that instead. A blob the team no longer stores once its sequence is drawn is not
    /// announced, since its announcement would follow the one of the blob that replaced it.
    /// An announced blob records the version it signs, which announcing it again carries.
    pub async fn publish(&self, blob: &str, version: u64) -> Result<bool> {
        ensure_peers_fetch(blob, version)?;
        if blob.len() > TEAM_BLOB_GROWTH_BUDGET_BYTES {
            log::warn!(
                "[Sync] Team blob exceeds the growth budget of {TEAM_BLOB_GROWTH_BUDGET_BYTES} bytes"
            );
        }
        let blob_hash = crypto::sha256_hex(blob.as_bytes());
        let Some(sequence) = self
            .sequence
            .next_for_stored(self.team_id, &blob_hash)
            .await?
        else {
            return Ok(false);
        };
        self.versions
            .write()
            .await
            .entry(self.team_id.to_string())
            .or_default()
            .record(blob_hash.clone(), version);
        self.published.insert(self.team_id, blob);
        self.announce(sequence, version, blob_hash, blob.len(), None)
            .await?;
        Ok(true)
    }

    /// Publishes the tombstone of a member removal, served only to the removed member whose
    /// base64 signing identity is `recipient`. It never enters the recent team blobs: it
    /// stays servable to every device of that member until `TOMBSTONE_RETENTION` ends, and
    /// [`Self::announce_tombstones`] repeats its announcement meanwhile. The removal that
    /// produced it recorded it, so that sync serves it again after a restart.
    pub async fn publish_tombstone(&self, blob: &str, version: u64, recipient: &str) -> Result<()> {
        ensure_peers_fetch(blob, version)?;
        let recipient = crypto::verifying_key_from_base64(recipient)?;
        // Held from the insertion to the announcement, so that a round announcing the older
        // tombstones again never gives one of them a later sequence.
        let _turn = self.sequence.tombstone_turn(self.team_id).await;
        let blob_hash =
            self.published
                .insert_tombstone(self.team_id, blob, version, recipient.to_bytes());
        let recipient = crypto::verifying_key_to_base64(&recipient);
        // A tombstone is never the stored team blob, so no stored blob replaces it.
        let sequence = self.sequence.next().await?;
        self.announce(sequence, version, blob_hash, blob.len(), Some(recipient))
            .await
    }

    /// Announces again the tombstones of the team within their retention, for a device of a
    /// removed member that missed their announcement or could not fetch the tombstone then.
    /// They go out in the order their removals recorded them, under the turn of the team that
    /// the publication of a new tombstone takes as well, so that the tombstone of the latest
    /// removal of a member takes the highest sequence and replaces the earlier ones in the
    /// lane that waits for them. A sequence that cannot be drawn ends the round with that
    /// failure, since the later tombstones would fail the same way, while a failed broadcast
    /// leaves them to announce and the round returns the first such failure at its end.
    pub async fn announce_tombstones(&self) -> Result<()> {
        if self.published.pending_tombstones(self.team_id).is_empty() {
            return Ok(());
        }
        let _turn = self.sequence.tombstone_turn(self.team_id).await;
        let mut failure = None;
        for tombstone in self.published.pending_tombstones(self.team_id) {
            let Ok(recipient) = VerifyingKey::from_bytes(&tombstone.recipient) else {
                continue;
            };
            let recipient = crypto::verifying_key_to_base64(&recipient);
            let sequence = self.sequence.next().await?;
            if let Err(e) = self
                .announce(
                    sequence,
                    tombstone.version,
                    tombstone.blob_hash,
                    tombstone.size,
                    Some(recipient),
                )
                .await
            {
                failure.get_or_insert(e);
            }
        }
        match failure {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    /// Broadcasts the announcement of the blob whose SHA-256 hex digest is `blob_hash` and
    /// length `size`, signed under `sequence`, for every member or, for a removal tombstone,
    /// for the member whose base64 signing identity is `recipient`.
    async fn announce(
        &self,
        sequence: u64,
        version: u64,
        blob_hash: String,
        size: usize,
        recipient: Option<String>,
    ) -> Result<()> {
        let blob = AnnouncedBlob {
            version,
            blob_hash,
            size,
        };
        let announcement = SyncMessage::announce(
            self.team_id,
            sequence,
            blob,
            self.provider,
            recipient,
            self.signer,
        );
        let wire = serde_json::to_vec(&announcement)
            .map_err(|e| TeamError::Sync(format!("Failed to serialize: {e}")))?;
        self.sender
            .broadcast(Bytes::from(wire))
            .await
            .map_err(|e| TeamError::Sync(format!("Broadcast failed: {e}")))
    }
}

/// Refuses a blob no peer would fetch.
fn ensure_peers_fetch(blob: &str, version: u64) -> Result<()> {
    if peers_fetch(blob.len()) {
        return Ok(());
    }
    Err(TeamError::Sync(format!(
        "Team blob v{version} is {} bytes, above the {MAX_TEAM_BLOB_BYTES} bytes peers fetch",
        blob.len()
    )))
}
