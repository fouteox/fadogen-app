use super::*;

impl BlobServer {
    pub fn new(published: PublishedBlobs, pool: SqlitePool) -> Self {
        Self {
            published,
            pool,
            deadline: FETCH_TIMEOUT,
            budget: parking_lot::Mutex::new(ResponseBudget::new(
                RESPONSE_BUDGET_BYTES,
                SIGNER_RESPONSE_BUDGET_BYTES,
            )),
            members: parking_lot::Mutex::new(TeamMembers::new()),
            member_reading: tokio::sync::Mutex::new(()),
            #[cfg(test)]
            secret_key: None,
            #[cfg(test)]
            blob_loads: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(test)]
            member_reads: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    /// Replaces the response budgets, so that a test sees responses stop once spent.
    #[cfg(test)]
    pub(super) fn with_response_budget(mut self, total: usize, per_signer: usize) -> Self {
        self.budget = parking_lot::Mutex::new(ResponseBudget::new(total, per_signer));
        self
    }

    /// Replaces the request deadline, so that a test sees a stalled request dropped.
    #[cfg(test)]
    pub(super) fn with_deadline(mut self, deadline: Duration) -> Self {
        self.deadline = deadline;
        self
    }

    /// Decrypts teams with `secret_key` instead of the keychain identity.
    #[cfg(test)]
    pub(in crate::domain::teams::sync) fn with_secret_key(mut self, secret_key: &str) -> Self {
        self.secret_key = Some(secret_key.to_string());
        self
    }

    /// Blob bytes answered within the current window, so that a test sees what requests
    /// cost this device.
    #[cfg(test)]
    pub(in crate::domain::teams::sync) fn answered_bytes(&self) -> usize {
        self.budget.lock().spent
    }

    /// The age key this device decrypts its teams with.
    fn secret_key(&self) -> Result<Option<String>> {
        #[cfg(test)]
        if let Some(secret_key) = &self.secret_key {
            return Ok(Some(secret_key.clone()));
        }
        crate::domain::identity::service::get_private_key()
            .map_err(|e| TeamError::Identity(e.to_string()))
    }

    /// The blob `signer` may fetch for `digest` within its response budget, only when its
    /// length is the announced `size`. Membership, length and budget are checked before a
    /// persisted blob is read, so a refused request reads none, and a wrong size is charged
    /// nothing.
    pub(super) async fn grant(
        &self,
        digest: &Digest,
        size: usize,
        signer: Signer,
    ) -> Result<Option<Arc<str>>> {
        // A persisted blob comes with its reserved reading, whose bytes are already spent.
        let (blob, read) = match self.published.find(digest) {
            Some(Servable::Tombstone { recipient, blob }) => {
                ((recipient == signer).then_some(blob), None)
            }
            Some(Servable::Team { team_id, blob }) => (
                self.is_member(&team_id, &signer).await?.then_some(blob),
                None,
            ),
            None => match self.read_persisted(digest, size, &signer).await? {
                Some((blob, read)) => (Some(blob), Some(read)),
                None => (None, None),
            },
        };
        // Served only under its exact length, so that an announcement understating the size
        // of a genuine blob makes its holder send nothing.
        let Some(blob) = blob.filter(|blob| blob.len() == size) else {
            return Ok(None);
        };
        if read.is_none() && !self.budget.lock().take(signer, blob.len()) {
            log::debug!("[Sync] Team blob response budget spent for this window");
            return Ok(None);
        }
        Ok(Some(blob))
    }

    /// The persisted team blob whose digest is `digest`, with the reading of its `size` bytes
    /// reserved for `signer`. It is read only once `signer` is known to be a current member
    /// of its team, its stored length is the announced `size`, and the window, which spends
    /// those bytes before the blob loads, still answers `signer` with no other request of
    /// theirs reading one. Members racing for a blob that fills the window thus load it once.
    async fn read_persisted(
        &self,
        digest: &Digest,
        size: usize,
        signer: &Signer,
    ) -> Result<Option<(Arc<str>, PersistedRead<'_>)>> {
        let repo = TeamRepository::new(self.pool.clone());
        let blob_hash = hex::encode(digest);
        let Some((team_id, len)) = repo.find_team_by_blob_hash(&blob_hash).await? else {
            return Ok(None);
        };
        if !self.is_member(&team_id, signer).await? || len != size as u64 {
            return Ok(None);
        }
        let Some(read) = PersistedRead::reserve(&self.budget, *signer, size) else {
            return Ok(None);
        };
        #[cfg(test)]
        {
            self.blob_loads
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        // The stored blob may have changed since its team was found.
        Ok(repo
            .find_blob_by_hash(&blob_hash)
            .await?
            .filter(|(found, _)| *found == team_id)
            .map(|(_, blob)| (Arc::from(blob), read)))
    }

    /// Whether `signer` is a current member of `team_id`, as this device's own copy of the
    /// team resolves its control plane, read again only once the stored blob changes. One
    /// request at a time reads a changed copy, and the requests that waited for it take the
    /// members it read.
    async fn is_member(&self, team_id: &str, signer: &Signer) -> Result<bool> {
        let repo = TeamRepository::new(self.pool.clone());
        if let Some(allowed) = self.cached_member(&repo, team_id, signer).await? {
            return Ok(allowed);
        }
        let _reading = self.member_reading.lock().await;
        if let Some(allowed) = self.cached_member(&repo, team_id, signer).await? {
            return Ok(allowed);
        }
        // The copy is read only once this device holds what decrypts it.
        let (Some(secret_key), Some(genesis)) = (
            self.secret_key()?,
            repo.get_trusted_genesis_hash(team_id).await?,
        ) else {
            return Ok(false);
        };
        #[cfg(test)]
        {
            self.member_reads
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        let Some(blob) = repo.get_blob(team_id).await? else {
            return Ok(false);
        };
        let members = member_identities(&blob, &secret_key, &genesis);
        let allowed = members.contains(signer);
        self.members.lock().insert(
            team_id.to_string(),
            (crypto::sha256_hex(blob.as_bytes()), members),
        );
        Ok(allowed)
    }

    /// Whether the members cached for `team_id` admit `signer`, when they were read from the
    /// blob the team stores now, or `None` when that blob must be read again. A team without
    /// a stored blob admits no one.
    async fn cached_member(
        &self,
        repo: &TeamRepository,
        team_id: &str,
        signer: &Signer,
    ) -> Result<Option<bool>> {
        let Some(stored_hash) = repo.get_blob_hash(team_id).await? else {
            return Ok(Some(false));
        };
        Ok(self
            .members
            .lock()
            .get(team_id)
            .filter(|(read_from, _)| *read_from == stored_hash)
            .map(|(_, members)| members.contains(signer)))
    }
}
