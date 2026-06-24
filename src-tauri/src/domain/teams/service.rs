//! Team business logic service.

use sqlx::SqlitePool;

use super::error::{Result, TeamError};
use super::model::{Team, TeamMember, TeamRole};
use super::{crypto, envelope, repository::TeamRepository, sync};
use crate::domain::identity;

/// Service for team business logic.
pub struct TeamService {
    repo: TeamRepository,
    secret_key: Option<String>,
}

/// Result of a blob rebuild: (blob_content, new_version).
pub type BlobUpdate = (String, u64);

/// Outcome of removing a member: the new team blob to broadcast, plus a one-shot
/// tombstone blob addressed to the removed member so they can authenticate their
/// own eviction.
pub struct RemovalUpdate {
    pub blob: BlobUpdate,
    pub tombstone: Option<BlobUpdate>,
}

/// Info needed at startup to subscribe and announce teams via P2P.
pub struct TeamSyncInfo {
    pub team_id: String,
    pub topic_id: String,
    pub version: u64,
    pub encrypted_blob: String,
}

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
    ) -> Result<String> {
        let now = crate::infra::now_rfc3339();
        let topic_id = sync::generate_topic_id()?;

        let payload = envelope::TeamPayload {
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
            }],
        };

        let (blob_content, vk_b64) = Self::create_initial_blob(&payload)?;
        TeamRepository::create_full_tx(tx, team_id, &now, &blob_content, &vk_b64).await?;

        Ok(topic_id)
    }

    /// Creates a new TeamService without a pre-fetched key (for read-only / no-crypto operations).
    pub fn new(pool: SqlitePool) -> Self {
        Self {
            repo: TeamRepository::new(pool),
            secret_key: None,
        }
    }

    /// Creates a new TeamService with a pre-fetched secret key (avoids repeated keychain lookups).
    pub fn with_key(pool: SqlitePool, secret_key: String) -> Self {
        Self {
            repo: TeamRepository::new(pool),
            secret_key: Some(secret_key),
        }
    }

    fn require_key(&self) -> Result<String> {
        match &self.secret_key {
            Some(k) => Ok(k.clone()),
            None => identity::service::require_private_key()
                .map_err(|e| TeamError::Identity(e.to_string())),
        }
    }

    // =========================================================================
    // TEAM CRUD
    // =========================================================================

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
        let team_id = uuid::Uuid::new_v4().to_string();

        let mut tx = self.repo.pool().begin().await?;
        let topic_id = Self::create_team_in_tx(
            &mut tx,
            &team_id,
            name,
            description,
            &public_key,
            creator_name.unwrap_or_default(),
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
            let decrypted = match envelope::decrypt_team_blob(
                blob_content,
                &secret_key,
                row.trusted_verifying_key.as_deref(),
            ) {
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
                team_id: row.id,
                topic_id,
                version: decrypted.version,
                encrypted_blob: blob_content.clone(),
            });
        }
        Ok(result)
    }

    /// Lists all teams with their data.
    pub async fn list_teams(&self) -> Result<Vec<Team>> {
        let rows = self.repo.get_all().await?;
        let secret_key = self.require_key()?;

        rows.into_iter()
            .map(|row| Self::build_team_with_key(row, &secret_key))
            .collect()
    }

    /// Resolves the current team: reads the persisted selection,
    /// falls back to the first team if needed, and persists the choice.
    pub async fn resolve_current_team(&self) -> Result<Option<Team>> {
        let saved_id = self.repo.get_current_team_id().await?;

        // Fast path: saved ID exists and team is loadable (single blob decryption).
        if let Some(ref id) = saved_id
            && let Ok(team) = self.get_team(id).await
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
        let decrypted = self.get_team_payload(id).await?;

        Self::require_admin(&decrypted)?;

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

    pub async fn delete_team(&self, id: &str) -> Result<()> {
        self.repo.delete(id).await
    }

    /// Saves a team received via an invitation (invitee side).
    pub async fn save_joined_team(
        &self,
        team_id: &str,
        blob: &str,
        verifying_key_b64: &str,
    ) -> Result<()> {
        let now = crate::infra::now_rfc3339();
        self.repo
            .create_with_id(team_id, &now, &now, Some(blob), Some(verifying_key_b64))
            .await?;
        self.repo.select_if_none(team_id).await
    }

    // =========================================================================
    // MEMBER MANAGEMENT
    // =========================================================================

    /// Removes a member from a team.
    /// Only admins can remove members. Cannot remove yourself.
    /// If the removed member was an admin, triggers a signing key rotation.
    pub async fn remove_member(&self, team_id: &str, public_key: &str) -> Result<RemovalUpdate> {
        let decrypted = self.get_team_payload(team_id).await?;
        Self::require_admin(&decrypted)?;

        let my_pubkey = self.get_my_public_key()?;
        if public_key == my_pubkey {
            return Err(TeamError::CannotRemoveSelf(
                "Use leave team instead".to_string(),
            ));
        }

        let target = decrypted
            .payload
            .members
            .iter()
            .find(|m| m.public_key == public_key)
            .ok_or_else(|| TeamError::MemberNotFound(public_key.to_string()))?;
        let target_was_admin = target.role == TeamRole::Admin;

        if target_was_admin {
            Self::guard_last_admin(&decrypted.payload.members, public_key)?;
        }

        let mut payload = decrypted.payload.clone();
        payload.members.retain(|m| m.public_key != public_key);

        self.rebuild_blob_for_removal(team_id, &payload, &decrypted, public_key, target_was_admin)
            .await
    }

    /// Updates a member's role.
    /// Only admins can update roles.
    /// If demoting an admin (Admin → Member), triggers a signing key rotation.
    pub async fn update_member_role(
        &self,
        team_id: &str,
        public_key: &str,
        new_role: TeamRole,
    ) -> Result<(TeamMember, BlobUpdate)> {
        let decrypted = self.get_team_payload(team_id).await?;
        Self::require_admin(&decrypted)?;

        let member = decrypted
            .payload
            .members
            .iter()
            .find(|m| m.public_key == public_key)
            .ok_or_else(|| TeamError::MemberNotFound(public_key.to_string()))?;
        let was_admin = member.role == TeamRole::Admin;
        let demoting = was_admin && new_role == TeamRole::Member;

        if demoting {
            Self::guard_last_admin(&decrypted.payload.members, public_key)?;
        }

        let mut payload = decrypted.payload.clone();
        let m = Self::find_member_mut(&mut payload, public_key)?;
        m.role = new_role;
        let updated_member = m.clone();

        let blob_update = if demoting {
            self.rebuild_blob_with_rotation(team_id, &payload, &decrypted)
                .await?
        } else {
            self.rebuild_blob(team_id, &payload, &decrypted).await?
        };

        Ok((updated_member, blob_update))
    }

    /// Updates a member's name, public key, and role.
    /// Only admins can update members.
    pub async fn update_member(
        &self,
        team_id: &str,
        current_public_key: &str,
        new_public_key: &str,
        name: &str,
        role: TeamRole,
    ) -> Result<(TeamMember, BlobUpdate)> {
        let cpk = current_public_key.to_string();
        let npk = new_public_key.to_string();
        let n = name.to_string();
        self.mutate_as_admin(team_id, move |payload, _| {
            if cpk != npk && payload.members.iter().any(|m| m.public_key == npk) {
                return Err(TeamError::MemberAlreadyExists(npk));
            }
            let member = Self::find_member_mut(payload, &cpk)?;
            member.public_key = npk;
            member.name = n;
            member.role = role;
            Ok(member.clone())
        })
        .await
    }

    /// Adds a member using an already-decrypted blob (avoids redundant decryption).
    pub async fn add_member_with_decrypted(
        &self,
        team_id: &str,
        decrypted: &envelope::DecryptedTeam,
        public_key: &str,
        name: &str,
        role: TeamRole,
    ) -> Result<(TeamMember, BlobUpdate)> {
        Self::require_admin(decrypted)?;

        let mut payload = decrypted.payload.clone();
        if payload.members.iter().any(|m| m.public_key == public_key) {
            return Err(TeamError::MemberAlreadyExists(public_key.to_string()));
        }

        let member = TeamMember {
            public_key: public_key.to_string(),
            name: name.to_string(),
            role,
            added_at: crate::infra::now_rfc3339(),
        };
        payload.members.push(member.clone());

        let blob_update = self.rebuild_blob(team_id, &payload, decrypted).await?;
        Ok((member, blob_update))
    }

    // =========================================================================
    // PRIVATE HELPERS
    // =========================================================================

    /// Decrypts the blob, checks admin rights, applies a mutation, and rebuilds the blob.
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
        let decrypted = self.get_team_payload(team_id).await?;
        Self::require_admin(&decrypted)?;
        let my_pubkey = self.get_my_public_key()?;
        let mut payload = decrypted.payload.clone();
        let result = mutate(&mut payload, &my_pubkey)?;
        let blob_update = self.rebuild_blob(team_id, &payload, &decrypted).await?;
        Ok((result, blob_update))
    }

    /// Checks that removing/demoting the target admin still leaves at least one admin.
    fn guard_last_admin(members: &[TeamMember], target_public_key: &str) -> Result<()> {
        let has_other_admin = members
            .iter()
            .any(|m| m.role == TeamRole::Admin && m.public_key != target_public_key);
        if !has_other_admin {
            return Err(TeamError::LastAdmin(
                "Cannot remove or demote the last admin".into(),
            ));
        }
        Ok(())
    }

    fn require_admin(decrypted: &envelope::DecryptedTeam) -> Result<()> {
        if !decrypted.is_admin {
            return Err(TeamError::NotAdmin("Admin rights required".to_string()));
        }
        Ok(())
    }

    fn find_member_mut<'a>(
        payload: &'a mut envelope::TeamPayload,
        public_key: &str,
    ) -> Result<&'a mut TeamMember> {
        payload
            .members
            .iter_mut()
            .find(|m| m.public_key == public_key)
            .ok_or_else(|| TeamError::MemberNotFound(public_key.to_string()))
    }

    /// Creates a fresh signing keypair + initial blob (version 1).
    /// Returns `(blob_content, verifying_key_b64)`.
    fn create_initial_blob(payload: &envelope::TeamPayload) -> Result<(String, String)> {
        let (signing_key, verifying_key) = crypto::generate_signing_keypair()?;
        let vk_b64 = crypto::verifying_key_to_base64(&verifying_key);
        let key_chain = envelope::KeyChainEntry::root(vk_b64.clone());

        let blob_content = envelope::create_team_blob(
            &payload.members,
            payload,
            &signing_key,
            &verifying_key,
            &key_chain,
            1,
        )?;

        Ok((blob_content, vk_b64))
    }

    /// Gets the full decrypted team data (payload, version, keys, admin status).
    pub async fn get_team_payload(&self, team_id: &str) -> Result<envelope::DecryptedTeam> {
        let row = self.repo.get_by_id(team_id).await?;
        let trusted_vk = row.trusted_verifying_key;
        let blob_content = row
            .encrypted_blob
            .ok_or_else(|| TeamError::NotFound(format!("Team {} has no blob", team_id)))?;

        let secret_key = self.require_key()?;

        envelope::decrypt_team_blob(&blob_content, &secret_key, trusted_vk.as_deref())
    }

    /// Rebuilds the team blob with updated payload, saves to DB.
    /// Returns (blob_content, new_version) for sync broadcast.
    async fn rebuild_blob(
        &self,
        team_id: &str,
        payload: &envelope::TeamPayload,
        decrypted: &envelope::DecryptedTeam,
    ) -> Result<BlobUpdate> {
        self.rebuild_blob_internal(team_id, payload, decrypted, false)
            .await
    }

    /// Rebuilds the team blob with a NEW signing keypair (key rotation).
    /// Used when an admin is removed or demoted -- the old signing key must
    /// be invalidated so the revoked admin cannot forge blobs.
    async fn rebuild_blob_with_rotation(
        &self,
        team_id: &str,
        payload: &envelope::TeamPayload,
        decrypted: &envelope::DecryptedTeam,
    ) -> Result<BlobUpdate> {
        self.rebuild_blob_internal(team_id, payload, decrypted, true)
            .await
    }

    /// Resolves the signing material for the next blob, rotating the team key
    /// when `rotate_key` is set (an admin was removed or demoted, so the old
    /// signing key must be invalidated).
    fn resolve_signing_material(
        decrypted: &envelope::DecryptedTeam,
        rotate_key: bool,
    ) -> Result<(
        ed25519_dalek::SigningKey,
        ed25519_dalek::VerifyingKey,
        Vec<envelope::KeyChainEntry>,
    )> {
        if rotate_key {
            let old_signing_key =
                crypto::signing_key_from_base64(decrypted.require_signing_key()?)?;
            let (new_sk, new_vk) = crypto::generate_signing_keypair()?;
            let mut chain = decrypted.key_chain.clone();
            chain.push(envelope::KeyChainEntry::rotation(&new_vk, &old_signing_key));
            Ok((new_sk, new_vk, chain))
        } else {
            let sk = crypto::signing_key_from_base64(decrypted.require_signing_key()?)?;
            let vk = crypto::verifying_key_from_base64(&decrypted.team_verifying_key)?;
            Ok((sk, vk, decrypted.key_chain.clone()))
        }
    }

    /// Builds and persists the next team blob from already-resolved signing
    /// material. Shared by the normal rebuild and the removal rebuild (which also
    /// needs the resolved keys to additionally sign a tombstone).
    async fn build_and_persist_blob(
        &self,
        team_id: &str,
        payload: &envelope::TeamPayload,
        signing_key: &ed25519_dalek::SigningKey,
        verifying_key: &ed25519_dalek::VerifyingKey,
        key_chain: &[envelope::KeyChainEntry],
        new_version: u64,
    ) -> Result<String> {
        let new_blob = envelope::create_team_blob(
            &payload.members,
            payload,
            signing_key,
            verifying_key,
            key_chain,
            new_version,
        )?;

        let vk_b64 = crypto::verifying_key_to_base64(verifying_key);
        self.repo
            .update_blob_with_verifying_key(team_id, &new_blob, &vk_b64)
            .await?;

        Ok(new_blob)
    }

    async fn rebuild_blob_internal(
        &self,
        team_id: &str,
        payload: &envelope::TeamPayload,
        decrypted: &envelope::DecryptedTeam,
        rotate_key: bool,
    ) -> Result<BlobUpdate> {
        let (signing_key, verifying_key, key_chain) =
            Self::resolve_signing_material(decrypted, rotate_key)?;
        let new_version = decrypted.version + 1;
        let new_blob = self
            .build_and_persist_blob(
                team_id,
                payload,
                &signing_key,
                &verifying_key,
                &key_chain,
                new_version,
            )
            .await?;

        Ok((new_blob, new_version))
    }

    /// Rebuilds the team blob after a member removal and additionally produces a
    /// one-shot tombstone blob addressed to the removed member.
    ///
    /// The tombstone is broadcast best-effort: a member offline at removal time
    /// will not receive it and keeps a stale local copy until they leave
    /// manually (the listener never deletes a team from an unauthenticated frame).
    async fn rebuild_blob_for_removal(
        &self,
        team_id: &str,
        payload: &envelope::TeamPayload,
        decrypted: &envelope::DecryptedTeam,
        removed_pubkey: &str,
        rotate_key: bool,
    ) -> Result<RemovalUpdate> {
        let (signing_key, verifying_key, key_chain) =
            Self::resolve_signing_material(decrypted, rotate_key)?;
        let new_version = decrypted.version + 1;
        let new_blob = self
            .build_and_persist_blob(
                team_id,
                payload,
                &signing_key,
                &verifying_key,
                &key_chain,
                new_version,
            )
            .await?;

        let tombstone = envelope::create_tombstone_blob(
            removed_pubkey,
            &payload.members,
            &payload.name,
            &signing_key,
            &verifying_key,
            &key_chain,
            new_version,
        )?;

        Ok(RemovalUpdate {
            blob: (new_blob, new_version),
            tombstone: Some((tombstone, new_version)),
        })
    }

    fn build_team(&self, row: super::model::TeamRow) -> Result<Team> {
        let secret_key = self.require_key()?;
        Self::build_team_with_key(row, &secret_key)
    }

    fn build_team_with_key(row: super::model::TeamRow, secret_key: &str) -> Result<Team> {
        let blob_content = row
            .encrypted_blob
            .as_ref()
            .ok_or_else(|| TeamError::NotFound(format!("Team {} has no blob", row.id)))?;

        let decrypted = envelope::decrypt_team_blob(
            blob_content,
            secret_key,
            row.trusted_verifying_key.as_deref(),
        )?;
        let role = if decrypted.is_admin {
            TeamRole::Admin
        } else {
            TeamRole::Member
        };

        Ok(row.into_team(decrypted.payload, role))
    }

    fn get_my_public_key(&self) -> Result<String> {
        let private_key = self.require_key()?;
        identity::service::derive_public_key(&private_key)
            .map_err(|e| TeamError::Identity(e.to_string()))
    }

    // =========================================================================
    // USER BLOB BACKUP (local teams)
    // =========================================================================

    /// Exports all teams for inclusion in the user blob.
    /// Preserves the raw encrypted blob (no re-encryption) so P2P sync
    /// continues to work after import on a new device with the same mnemonic.
    pub async fn export_local_teams_for_blob(
        &self,
    ) -> Result<Vec<crate::domain::blob::model::LocalTeamBackup>> {
        use crate::domain::blob::model::{LocalTeamBackup, PeerBackup};

        let rows = self.repo.get_all().await?;
        let peer_repo = super::sync::peers::PeerRepository::new(self.repo.pool().clone());
        let mut backups = Vec::new();

        for row in rows {
            let Some(encrypted_blob) = row.encrypted_blob else {
                log::warn!("[Teams] Skipping team {} for backup: no blob", row.id);
                continue;
            };
            let Some(trusted_verifying_key) = row.trusted_verifying_key else {
                log::warn!(
                    "[Teams] Skipping team {} for backup: no verifying key",
                    row.id
                );
                continue;
            };

            let peers = match peer_repo.get_peers(&row.id).await {
                Ok(p) => p
                    .into_iter()
                    .map(|p| PeerBackup { node_id: p.node_id })
                    .collect(),
                Err(e) => {
                    log::warn!("[Teams] Failed to load peers for team {}: {}", row.id, e);
                    vec![]
                }
            };

            backups.push(LocalTeamBackup {
                id: row.id,
                encrypted_blob,
                trusted_verifying_key,
                peers,
                created_at: row.created_at,
                updated_at: row.updated_at,
            });
        }

        Ok(backups)
    }

    /// Imports teams from the user blob backup.
    /// Stores the raw encrypted blob and populates relational tables for offline access.
    pub async fn import_local_teams_from_blob(
        &self,
        backups: Vec<crate::domain::blob::model::LocalTeamBackup>,
    ) -> Result<()> {
        let peer_repo = super::sync::peers::PeerRepository::new(self.repo.pool().clone());

        for backup in backups {
            if self.repo.exists(&backup.id).await? {
                log::info!(
                    "[Teams] Skipping import of team {}: already exists",
                    backup.id
                );
                continue;
            }

            // Store the raw blob as-is (preserves topic_id, signing keys, etc.)
            self.repo
                .create_with_id(
                    &backup.id,
                    &backup.created_at,
                    &backup.updated_at,
                    Some(&backup.encrypted_blob),
                    Some(&backup.trusted_verifying_key),
                )
                .await?;

            // Populate relational tables (integrations, servers) for offline access
            if let Ok(secret_key) = self.require_key() {
                match envelope::decrypt_team_blob(
                    &backup.encrypted_blob,
                    &secret_key,
                    Some(&backup.trusted_verifying_key),
                ) {
                    Ok(decrypted) => {
                        let integration_rows: Vec<_> = decrypted
                            .payload
                            .integrations
                            .iter()
                            .map(super::model::IntegrationRow::from)
                            .collect();
                        let server_rows: Vec<_> = decrypted
                            .payload
                            .servers
                            .iter()
                            .map(super::model::ServerRow::from)
                            .collect();

                        let mut tx = self.repo.pool().begin().await?;
                        super::repository::TeamRepository::replace_integrations_tx(
                            &mut tx,
                            &backup.id,
                            &integration_rows,
                        )
                        .await?;
                        super::repository::TeamRepository::replace_servers_tx(
                            &mut tx,
                            &backup.id,
                            &server_rows,
                        )
                        .await?;
                        tx.commit().await?;
                    }
                    Err(e) => {
                        log::warn!(
                            "[Teams] Could not decrypt blob for team {} during import, \
                             relational tables will populate on next sync: {}",
                            backup.id,
                            e
                        );
                    }
                }
            }

            // Restore peers for P2P bootstrap
            for peer in &backup.peers {
                if let Err(e) = peer_repo.upsert_peer(&backup.id, &peer.node_id).await {
                    log::warn!(
                        "[Teams] Failed to insert peer {} for team {}: {}",
                        peer.node_id,
                        backup.id,
                        e
                    );
                }
            }

            log::info!(
                "[Teams] Imported team {} with {} peer(s)",
                backup.id,
                backup.peers.len()
            );
        }

        Ok(())
    }
}
