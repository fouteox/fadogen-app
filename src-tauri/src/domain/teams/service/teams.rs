use super::*;

impl TeamService {
    /// Creates a team inside an existing transaction (shared logic for standalone and blob bootstrap).
    /// Returns the topic_id so the caller can subscribe to gossip after commit.
    pub async fn create_team_in_tx(
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        team_id: &str,
        name: &str,
        description: Option<&str>,
        creator_public_key: &str,
        creator_name: &str,
        creator_signing_key: &ed25519_dalek::SigningKey,
    ) -> Result<String> {
        let now = crate::infra::now_rfc3339();
        let topic_id = sync::generate_topic_id()?;

        let payload = envelope::TeamPayload {
            deployment_sites: vec![],
            site_secret_emissions: vec![],
            site_secret_incidents: vec![],
            retired_integrations: vec![],
            name: name.to_string(),
            description: description
                .filter(|s| !s.trim().is_empty())
                .map(String::from),
            topic_id: Some(topic_id.clone()),
            integrations: vec![],
            servers: vec![],
            members: vec![TeamMember {
                public_key: creator_public_key.to_string(),
                name: creator_name.to_string(),
                role: TeamRole::Admin,
                added_at: now.clone(),
                signing_identity: crypto::verifying_key_to_base64(
                    &creator_signing_key.verifying_key(),
                ),
            }],
            rotation_generation: 0,
        };

        let (blob_content, genesis_hash) =
            Self::create_initial_blob(&payload, creator_signing_key)?;
        TeamRepository::create_full_tx(tx, team_id, &now, &blob_content, &genesis_hash).await?;

        Ok(topic_id)
    }

    /// Creates a new team.
    /// Generates an Ed25519 signing keypair, creates the initial blob,
    /// and assigns a gossip TopicId for P2P sync.
    /// Returns `(Team, topic_id)` so the caller can subscribe to gossip.
    pub async fn create_team(
        &self,
        name: &str,
        description: Option<&str>,
        creator_name: Option<&str>,
    ) -> Result<(Team, String)> {
        let public_key = self.get_my_public_key()?;
        let signing_key = self.get_my_signing_keypair()?;
        let team_id = uuid::Uuid::new_v4().to_string();

        let mut tx = self.repo.pool().begin().await?;
        let topic_id = Self::create_team_in_tx(
            &mut tx,
            &team_id,
            name,
            description,
            &public_key,
            creator_name.unwrap_or_default(),
            &signing_key,
        )
        .await?;
        tx.commit().await?;

        self.repo.select_if_none(&team_id).await?;

        let row = self.repo.get_by_id(&team_id).await?;
        let team = self.build_team(row)?;

        Ok((team, topic_id))
    }

    /// Returns sync info for all teams that have a topic_id.
    /// Used at startup to subscribe to gossip topics, populate blob version cache,
    /// and announce current blobs to peers.
    pub async fn get_all_with_topic(&self) -> Result<Vec<TeamSyncInfo>> {
        let rows = self.repo.get_all().await?;
        let secret_key = self.require_key()?;

        let mut result = Vec::new();
        for row in rows {
            let Some(blob_content) = &row.encrypted_blob else {
                continue;
            };
            let Some(trusted_genesis) = &row.trusted_genesis_hash else {
                log::warn!("[Teams] Team {} has no genesis anchor, skipping", row.id);
                continue;
            };
            let decrypted =
                match envelope::decrypt_team_blob(blob_content, &secret_key, trusted_genesis) {
                    Ok(d) => d,
                    Err(_) => {
                        log::warn!(
                            "[Teams] Failed to decrypt blob for team {}, skipping",
                            row.id
                        );
                        continue;
                    }
                };
            let Some(topic_id) = decrypted.payload.topic_id else {
                continue;
            };
            result.push(TeamSyncInfo {
                trusted_genesis_hash: trusted_genesis.clone(),
                team_id: row.id,
                topic_id,
                version: decrypted.version,
                encrypted_blob: blob_content.clone(),
            });
        }
        Ok(result)
    }

    /// Lists all teams with their data. A team whose blob cannot be decrypted
    /// (e.g. a corrupt or pre-CRDT legacy blob) is skipped with a warning rather
    /// than failing the whole listing, mirroring [`Self::get_all_with_topic`]. A
    /// soft-evicted team is hidden too: its retained blob still decrypts (we never
    /// adopted the tombstone), but the user has been removed, so it must not surface as
    /// active while it waits out the recovery window.
    pub async fn list_teams(&self) -> Result<Vec<Team>> {
        let rows = self.repo.get_all().await?;
        let secret_key = self.require_key()?;

        Ok(rows
            .into_iter()
            .filter(|row| row.evicted_at.is_none())
            .filter_map(|row| {
                let team_id = row.id.clone();
                Self::build_team_with_key(row, &secret_key)
                    .inspect_err(|e| log::warn!("[Teams] Skipping team {team_id} in list: {e}"))
                    .ok()
            })
            .collect())
    }

    /// Resolves the current team: reads the persisted selection,
    /// falls back to the first team if needed, and persists the choice.
    pub async fn resolve_current_team(&self) -> Result<Option<Team>> {
        let saved_id = self.repo.get_current_team_id().await?;

        // Fast path: saved ID exists, is not soft-evicted, and loads (single decrypt).
        if let Some(ref id) = saved_id
            && let Ok(row) = self.repo.get_by_id(id).await
            && row.evicted_at.is_none()
            && let Ok(team) = self.build_team(row)
        {
            return Ok(Some(team));
        }

        // Slow path: list all teams and pick the first one.
        let teams = self.list_teams().await?;
        let team = teams.into_iter().next();

        let new_id = team.as_ref().map(|t| t.id.as_str());
        if saved_id.as_deref() != new_id {
            self.repo.set_current_team_id(new_id).await?;
        }

        Ok(team)
    }

    pub async fn select_team(&self, team_id: &str) -> Result<()> {
        self.repo.set_current_team_id(Some(team_id)).await
    }

    pub async fn get_team(&self, id: &str) -> Result<Team> {
        let row = self.repo.get_by_id(id).await?;
        self.build_team(row)
    }

    /// Updates a team's name and description.
    /// Updates the blob only (single source of truth).
    pub async fn update_team(
        &self,
        id: &str,
        name: &str,
        description: Option<&str>,
    ) -> Result<(Team, Option<BlobUpdate>)> {
        let description = description.filter(|s| !s.trim().is_empty());
        let (_guard, decrypted) = self.lock_and_load_admin(id).await?;

        let mut payload = decrypted.payload.clone();
        payload.name = name.to_string();
        payload.description = description.map(String::from);

        let update = self.rebuild_blob(id, &payload, &decrypted).await?;
        log::info!(
            "[Teams] Team {} renamed to \"{}\" in database (blob v{})",
            id,
            name,
            update.1
        );

        let row = self.repo.get_by_id(id).await?;
        let team = self.build_team(row)?;
        Ok((team, Some(update)))
    }

    /// Deletes a team from this device, unless this device still owes a removed member of it
    /// the tombstone that authenticates its eviction, which deleting the team would drop: the
    /// deletion then waits for the retention of that tombstone to end. It checks and deletes
    /// in one statement, under the lease and the blob lock a removal takes, so that no
    /// removal lands between the two.
    pub async fn delete_team(&self, id: &str) -> Result<()> {
        let _publications = crate::domain::servers::deployment::secrets::lease::exclusive(id).await;
        let _guard = crate::domain::teams::blob_lock::lock(id).await;
        loop {
            let now = chrono::Utc::now().to_rfc3339();
            if self.repo.delete_unless_tombstones_pending(id, &now).await? {
                return Ok(());
            }
            match self.repo.tombstones_pending_until(id, &now).await? {
                Some(until) => {
                    return Err(TeamError::InvalidInput(format!(
                        "This device still delivers the removal of a member of this team until {}, so the team cannot be deleted before then",
                        minute_after(&until)
                    )));
                }
                None if !self.repo.exists(id).await? => return Ok(()),
                // The last tombstone expired between the two statements, which a removal on
                // another team may have forgotten meanwhile: try the deletion again.
                None => {}
            }
        }
    }

    /// Saves a team received via an invitation (invitee side), once its user has confirmed
    /// that it comes from the admin who invited them, and returns its version. That
    /// confirmation is what the trust on first use rests on: the hash of the blob's
    /// genesis op ([`envelope::peek_genesis`]) is pinned as the control-plane anchor, and
    /// the blob is then fully verified against it.
    pub async fn save_joined_team(&self, team_id: &str, blob: &str) -> Result<u64> {
        let secret_key = self.require_key()?;
        let genesis_hash = envelope::peek_genesis(blob, &secret_key)?;
        let version = envelope::decrypt_team_blob(blob, &secret_key, &genesis_hash)?.version;
        let now = crate::infra::now_rfc3339();
        self.repo
            .create_with_id(team_id, &now, &now, Some(blob), Some(&genesis_hash))
            .await?;
        self.repo.select_if_none(team_id).await?;
        Ok(version)
    }

    fn build_team(&self, row: crate::domain::teams::model::TeamRow) -> Result<Team> {
        let secret_key = self.require_key()?;
        Self::build_team_with_key(row, &secret_key)
    }

    fn build_team_with_key(
        row: crate::domain::teams::model::TeamRow,
        secret_key: &str,
    ) -> Result<Team> {
        let blob_content = row
            .encrypted_blob
            .as_ref()
            .ok_or_else(|| TeamError::NotFound(format!("Team {} has no blob", row.id)))?;
        let trusted_genesis = row.trusted_genesis_hash.as_deref().ok_or_else(|| {
            TeamError::SignatureInvalid(format!("Team {} has no genesis anchor", row.id))
        })?;

        let decrypted = envelope::decrypt_team_blob(blob_content, secret_key, trusted_genesis)?;
        let role = if decrypted.is_admin {
            TeamRole::Admin
        } else {
            TeamRole::Member
        };

        Ok(row.into_team(decrypted.payload, role))
    }
}
