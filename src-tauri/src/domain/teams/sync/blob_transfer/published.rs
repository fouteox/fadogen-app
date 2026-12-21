use super::*;

impl PublishedBlobs {
    /// Keeps a team blob servable as the most recent entry and returns its SHA-256 hex
    /// digest.
    pub fn insert(&self, team_id: &str, blob: &str) -> String {
        let digest = crypto::sha256(blob.as_bytes());
        let mut held = self.0.lock();
        let recent = &mut held.recent;
        recent.retain(|announced| announced.digest != digest);
        recent.push_back(Announced {
            digest,
            team_id: team_id.to_string(),
            blob: Arc::from(blob),
        });
        while recent.len() > PUBLISHED_CAPACITY
            || (recent.len() > 1
                && recent
                    .iter()
                    .map(|announced| announced.blob.len())
                    .sum::<usize>()
                    > PUBLISHED_MAX_BYTES)
        {
            recent.pop_front();
        }
        hex::encode(digest)
    }

    /// Keeps a removal tombstone servable to every device of `recipient` until
    /// `TOMBSTONE_RETENTION` ends, or until its first expiry when it is held already, and
    /// returns its SHA-256 hex digest.
    pub(super) fn insert_tombstone(
        &self,
        team_id: &str,
        blob: &str,
        version: u64,
        recipient: Signer,
    ) -> String {
        let expires = Instant::now() + TOMBSTONE_RETENTION;
        self.hold_tombstone(team_id, blob, version, recipient, expires)
    }

    /// Keeps a removal tombstone servable to every device of `recipient` until `expires`,
    /// and returns its SHA-256 hex digest. No count bounds the tombstones held, since only a
    /// removal by this device adds one. A tombstone takes its place in the order of removals
    /// when it is first held.
    pub(super) fn hold_tombstone(
        &self,
        team_id: &str,
        blob: &str,
        version: u64,
        recipient: Signer,
        expires: Instant,
    ) -> String {
        let digest = crypto::sha256(blob.as_bytes());
        let mut guard = self.0.lock();
        let held = &mut *guard;
        held.prune_tombstones(Instant::now());
        if let std::collections::hash_map::Entry::Vacant(entry) = held.tombstones.entry(digest) {
            entry.insert(Tombstone {
                team_id: team_id.to_string(),
                blob: Arc::from(blob),
                version,
                recipient,
                expires,
                order: held.next_order,
            });
            held.next_order += 1;
        }
        hex::encode(digest)
    }

    /// Serves again the tombstones that the removals of this device recorded, as long as
    /// their retention runs, as when sync starts after a restart, and returns the teams of
    /// those it did not hold yet, once each. The order of removals is restored under one
    /// lock, so that no announcement round sees it half restored: every recorded tombstone,
    /// held already or not, takes its place again in the order the removals recorded them,
    /// and a tombstone held but not among the records read, published after they were read,
    /// goes after them. A record that does not parse is skipped.
    pub async fn load_tombstones(&self, pool: &SqlitePool) -> Result<Vec<String>> {
        let now = chrono::Utc::now();
        let recorded: Vec<_> = TeamRepository::new(pool.clone())
            .pending_tombstones(&now.to_rfc3339())
            .await?
            .into_iter()
            .filter_map(|tombstone| {
                let remaining = chrono::DateTime::parse_from_rfc3339(&tombstone.expires_at)
                    .ok()
                    .and_then(|expires| {
                        (expires.with_timezone(&chrono::Utc) - now).to_std().ok()
                    })?;
                let recipient = crypto::verifying_key_from_base64(&tombstone.recipient).ok()?;
                let digest = crypto::sha256(tombstone.blob.as_bytes());
                Some((digest, tombstone, recipient.to_bytes(), remaining))
            })
            .collect();
        let recorded_digests: HashSet<Digest> =
            recorded.iter().map(|(digest, ..)| *digest).collect();
        let mut guard = self.0.lock();
        let held = &mut *guard;
        let loaded_at = Instant::now();
        held.prune_tombstones(loaded_at);
        let mut unrecorded: Vec<(u64, Digest)> = held
            .tombstones
            .iter()
            .filter(|(digest, _)| !recorded_digests.contains(*digest))
            .map(|(digest, tombstone)| (tombstone.order, *digest))
            .collect();
        unrecorded.sort_unstable();
        let mut added = Vec::new();
        for (digest, tombstone, recipient, remaining) in recorded {
            let order = held.next_order;
            held.next_order += 1;
            match held.tombstones.entry(digest) {
                std::collections::hash_map::Entry::Occupied(mut entry) => {
                    entry.get_mut().order = order;
                }
                std::collections::hash_map::Entry::Vacant(entry) => {
                    entry.insert(Tombstone {
                        team_id: tombstone.team_id.clone(),
                        blob: Arc::from(tombstone.blob.as_str()),
                        version: tombstone.version as u64,
                        recipient,
                        expires: loaded_at + remaining,
                        order,
                    });
                    if !added.contains(&tombstone.team_id) {
                        added.push(tombstone.team_id);
                    }
                }
            }
        }
        for (_, digest) in unrecorded {
            if let Some(tombstone) = held.tombstones.get_mut(&digest) {
                tombstone.order = held.next_order;
                held.next_order += 1;
            }
        }
        Ok(added)
    }

    /// The tombstones of `team_id` within their retention, in the order of removals: the order
    /// they were first held, which each load of the recorded tombstones restores to the order
    /// their removals recorded them, so that announcing them again gives the latest removal of
    /// a member the highest sequence.
    pub(super) fn pending_tombstones(&self, team_id: &str) -> Vec<PendingTombstone> {
        let mut held = self.0.lock();
        held.prune_tombstones(Instant::now());
        let mut pending: Vec<_> = held
            .tombstones
            .iter()
            .filter(|(_, tombstone)| tombstone.team_id == team_id)
            .collect();
        pending.sort_by_key(|(_, tombstone)| tombstone.order);
        pending
            .into_iter()
            .map(|(digest, tombstone)| PendingTombstone {
                blob_hash: hex::encode(digest),
                version: tombstone.version,
                size: tombstone.blob.len(),
                recipient: tombstone.recipient,
            })
            .collect()
    }

    /// What this device holds for `digest` among the blobs it announced.
    pub(super) fn find(&self, digest: &Digest) -> Option<Servable> {
        let mut held = self.0.lock();
        held.prune_tombstones(Instant::now());
        if let Some(tombstone) = held.tombstones.get(digest) {
            return Some(Servable::Tombstone {
                recipient: tombstone.recipient,
                blob: Arc::clone(&tombstone.blob),
            });
        }
        held.recent
            .iter()
            .find(|announced| announced.digest == *digest)
            .map(|announced| Servable::Team {
                team_id: announced.team_id.clone(),
                blob: Arc::clone(&announced.blob),
            })
    }
}
