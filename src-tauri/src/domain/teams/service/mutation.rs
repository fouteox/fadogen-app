use super::*;

impl TeamService {
    /// Single entry point for every admin blob mutation: acquires the per-team
    /// blob lock, loads the decrypted payload, and asserts admin rights. Holding
    /// the lock across the read serializes the whole read-modify-write so two
    /// concurrent mutators can't both read version N and both mint N+1 (the
    /// lost update); the version lives inside the encrypted blob, so there is no
    /// SQL-level CAS to lean on.
    ///
    /// The returned guard MUST stay bound (as `_guard`) until the rebuild/persist
    /// completes, dropping it early reopens the race window.
    pub(super) async fn lock_and_load_admin(
        &self,
        team_id: &str,
    ) -> Result<(tokio::sync::OwnedMutexGuard<()>, envelope::DecryptedTeam)> {
        let guard = crate::domain::teams::blob_lock::lock(team_id).await;
        let decrypted = self.get_team_payload(team_id).await?;
        #[cfg(test)]
        crate::domain::teams::blob_lock::test_pause(team_id).await;
        Self::require_admin(&decrypted)?;
        Ok((guard, decrypted))
    }

    /// Applies a mutation under the team blob lock and rebuilds the blob.
    /// The closure receives `(&mut TeamPayload, &str)` where the second argument is the
    /// current user's public key (needed by `remove_member`, ignored by other mutations).
    pub(crate) async fn mutate_as_admin<T, F>(
        &self,
        team_id: &str,
        mutate: F,
    ) -> Result<(T, BlobUpdate)>
    where
        F: FnOnce(&mut envelope::TeamPayload, &str) -> Result<T>,
    {
        self.mutate_with_policy(team_id, SizePolicy::Unrefusable, mutate)
            .await
    }

    /// Like [`Self::mutate_as_admin`], but refuses to persist a blob past the growth
    /// budget ([`sync::protocol::TEAM_BLOB_GROWTH_BUDGET_BYTES`]). Writes that add records
    /// to the team use it, which leaves the headroom below what peers fetch to the
    /// writes that are never refused and to the listener's merges.
    pub(crate) async fn mutate_as_admin_within_growth_budget<T, F>(
        &self,
        team_id: &str,
        mutate: F,
    ) -> Result<(T, BlobUpdate)>
    where
        F: FnOnce(&mut envelope::TeamPayload, &str) -> Result<T>,
    {
        self.mutate_with_policy(team_id, SizePolicy::GrowthBudget, mutate)
            .await
    }

    /// Refuses up front a write that adds records once the stored blob is past the
    /// growth budget. For a write that records an external side effect, such as a server
    /// created at a cloud provider, which must be persisted once it has happened.
    pub(crate) async fn ensure_within_growth_budget(&self, team_id: &str) -> Result<()> {
        let stored = self.repo.get_blob(team_id).await?.unwrap_or_default();
        if stored.len() > self.growth_budget_bytes {
            return Err(Self::too_large_to_synchronize());
        }
        Ok(())
    }

    pub(super) fn too_large_to_synchronize() -> TeamError {
        TeamError::InvalidInput(
            "This change would make the team data too large to synchronize with other devices"
                .into(),
        )
    }

    async fn mutate_with_policy<T, F>(
        &self,
        team_id: &str,
        policy: SizePolicy,
        mutate: F,
    ) -> Result<(T, BlobUpdate)>
    where
        F: FnOnce(&mut envelope::TeamPayload, &str) -> Result<T>,
    {
        let (_guard, decrypted) = self.lock_and_load_admin(team_id).await?;
        let my_pubkey = self.get_my_public_key()?;
        let mut payload = decrypted.payload.clone();
        let result = mutate(&mut payload, &my_pubkey)?;
        let blob_update = self
            .rebuild_blob_internal(team_id, &payload, &decrypted, false, policy)
            .await?;
        Ok((result, blob_update))
    }

    fn require_admin(decrypted: &envelope::DecryptedTeam) -> Result<()> {
        if !decrypted.is_admin {
            return Err(TeamError::NotAdmin("Admin rights required".to_string()));
        }
        Ok(())
    }

    /// Gets the full decrypted team data (payload, version, keys, admin status).
    pub async fn get_team_payload(&self, team_id: &str) -> Result<envelope::DecryptedTeam> {
        let row = self.repo.get_by_id(team_id).await?;
        let trusted_genesis = row.trusted_genesis_hash.ok_or_else(|| {
            TeamError::SignatureInvalid(format!("Team {team_id} has no genesis anchor"))
        })?;
        let blob_content = row
            .encrypted_blob
            .ok_or_else(|| TeamError::NotFound(format!("Team {} has no blob", team_id)))?;

        let secret_key = self.require_key()?;

        envelope::decrypt_team_blob(&blob_content, &secret_key, &trusted_genesis)
    }
}
