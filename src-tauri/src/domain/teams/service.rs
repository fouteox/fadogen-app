//! Team business logic service.

use chrono::Utc;

use sqlx::SqlitePool;

use super::model::{Team, TeamMember, TeamRole};
use super::{crypto, envelope, repository::TeamRepository, sync};
use crate::domain::identity;
use crate::error::{AppError, Result};

/// Service for team business logic.
pub struct TeamService {
    repo: TeamRepository,
    secret_key: Option<String>,
}

/// Result of a blob rebuild: (blob_content, new_version).
pub type BlobUpdate = (String, u64);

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
        let now = Utc::now().to_rfc3339();
        let topic_id = sync::generate_topic_id()?;

        let payload = envelope::TeamPayload {
            name: name.to_string(),
            description: description.filter(|s| !s.trim().is_empty()).map(String::from),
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

    /// Returns the stored secret key, or fetches it from the keychain as fallback.
    fn require_key(&self) -> Result<String> {
        match &self.secret_key {
            Some(k) => Ok(k.clone()),
            None => identity::service::require_private_key(),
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
            if let Some(blob_content) = &row.encrypted_blob {
                if let Ok(decrypted) = envelope::decrypt_team_blob(blob_content, &secret_key, None) {
                    if let Some(topic_id) = decrypted.payload.topic_id {
                        result.push(TeamSyncInfo {
                            team_id: row.id,
                            topic_id,
                            version: decrypted.version,
                            encrypted_blob: blob_content.clone(),
                        });
                    }
                } else {
                    log::warn!("[Teams] Failed to decrypt blob for team {}, skipping", row.id);
                }
            }
        }
        Ok(result)
    }

    /// Lists all teams with their data.
    pub async fn list_teams(&self) -> Result<Vec<Team>> {
        let rows = self.repo.get_all().await?;
        let secret_key = self.require_key()?;

        let mut teams = Vec::new();
        for row in rows {
            let team = Self::build_team_with_key(row, &secret_key)?;
            teams.push(team);
        }

        Ok(teams)
    }

    /// Resolves the current team: reads the persisted selection,
    /// falls back to the first team if needed, and persists the choice.
    pub async fn resolve_current_team(&self) -> Result<Option<Team>> {
        let saved_id = self.repo.get_current_team_id().await?;

        // Fast path: saved ID exists and team is loadable (single blob decryption).
        if let Some(ref id) = saved_id {
            if let Ok(team) = self.get_team(id).await {
                return Ok(Some(team));
            }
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

    /// Persists the selected team ID.
    pub async fn select_team(&self, team_id: &str) -> Result<()> {
        self.repo.set_current_team_id(Some(team_id)).await
    }

    /// Gets a team by ID.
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
            id, name, update.1
        );

        let row = self.repo.get_by_id(id).await?;
        let team = self.build_team(row)?;
        Ok((team, Some(update)))
    }

    /// Deletes a team by ID.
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
        let now = Utc::now().to_rfc3339();
        self.repo
            .create_with_id(team_id, &now, &now, Some(blob), Some(verifying_key_b64))
            .await
    }

    // =========================================================================
    // MEMBER MANAGEMENT
    // =========================================================================

    /// Removes a member from a team.
    /// Only admins can remove members. Cannot remove yourself.
    pub async fn remove_member(&self, team_id: &str, public_key: &str) -> Result<BlobUpdate> {
        let pk = public_key.to_string();
        let ((), blob_update) = self
            .mutate_as_admin(team_id, move |payload, my_pubkey| {
                if pk == my_pubkey {
                    return Err(AppError::CannotRemoveSelf(
                        "Use leave team instead".to_string(),
                    ));
                }
                let initial_len = payload.members.len();
                payload.members.retain(|m| m.public_key != pk);
                if payload.members.len() == initial_len {
                    return Err(AppError::MemberNotFound(pk));
                }
                Ok(())
            })
            .await?;
        Ok(blob_update)
    }

    /// Updates a member's role.
    /// Only admins can update roles.
    pub async fn update_member_role(
        &self,
        team_id: &str,
        public_key: &str,
        new_role: TeamRole,
    ) -> Result<(TeamMember, BlobUpdate)> {
        let pk = public_key.to_string();
        self.mutate_as_admin(team_id, move |payload, _| {
            let member = Self::find_member_mut(payload, &pk)?;
            member.role = new_role;
            Ok(member.clone())
        })
        .await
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
                return Err(AppError::MemberAlreadyExists(npk));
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
            return Err(AppError::MemberAlreadyExists(public_key.to_string()));
        }

        let member = TeamMember {
            public_key: public_key.to_string(),
            name: name.to_string(),
            role,
            added_at: Utc::now().to_rfc3339(),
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
    async fn mutate_as_admin<T, F>(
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

    fn require_admin(decrypted: &envelope::DecryptedTeam) -> Result<()> {
        if !decrypted.is_admin {
            return Err(AppError::NotAdmin(
                "Admin rights required".to_string(),
            ));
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
            .ok_or_else(|| AppError::MemberNotFound(public_key.to_string()))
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
    pub async fn get_team_payload(
        &self,
        team_id: &str,
    ) -> Result<envelope::DecryptedTeam> {
        let row = self.repo.get_by_id(team_id).await?;
        let blob_content = row.encrypted_blob.ok_or_else(|| {
            AppError::TeamNotFound(format!("Team {} has no blob", team_id))
        })?;

        let secret_key = self.require_key()?;

        envelope::decrypt_team_blob(&blob_content, &secret_key, None)
    }

    /// Rebuilds the team blob with updated payload, saves to DB.
    /// Returns (blob_content, new_version) for sync broadcast.
    async fn rebuild_blob(
        &self,
        team_id: &str,
        payload: &envelope::TeamPayload,
        decrypted: &envelope::DecryptedTeam,
    ) -> Result<BlobUpdate> {
        let signing_key_b64 = decrypted.team_signing_key.as_ref().ok_or_else(|| {
            AppError::NotAdmin("Admin signing key not available".to_string())
        })?;

        let signing_key = crypto::signing_key_from_base64(signing_key_b64)?;
        let verifying_key = crypto::verifying_key_from_base64(&decrypted.team_verifying_key)?;

        let key_chain = envelope::KeyChainEntry::root(decrypted.team_verifying_key.clone());

        let new_version = decrypted.version + 1;

        let new_blob = envelope::create_team_blob(
            &payload.members,
            payload,
            &signing_key,
            &verifying_key,
            &key_chain,
            new_version,
        )?;

        self.repo
            .update_blob_with_verifying_key(team_id, &new_blob, &decrypted.team_verifying_key)
            .await?;

        Ok((new_blob, new_version))
    }

    /// Builds a team with all data from the decrypted blob.
    fn build_team(&self, row: super::model::TeamRow) -> Result<Team> {
        let secret_key = self.require_key()?;
        Self::build_team_with_key(row, &secret_key)
    }

    /// Builds a team using a pre-fetched secret key (avoids repeated keychain lookups).
    fn build_team_with_key(row: super::model::TeamRow, secret_key: &str) -> Result<Team> {
        let team_id = row.id.clone();
        let blob_content = row.encrypted_blob.as_ref().ok_or_else(|| {
            AppError::TeamNotFound(format!("Team {} has no blob", team_id))
        })?;

        let decrypted = envelope::decrypt_team_blob(blob_content, secret_key, None)?;
        let role = if decrypted.is_admin {
            TeamRole::Admin
        } else {
            TeamRole::Member
        };

        Ok(row.into_team(decrypted.payload, role))
    }

    /// Gets the current user's public key.
    fn get_my_public_key(&self) -> Result<String> {
        let private_key = self.require_key()?;
        identity::service::derive_public_key(&private_key)
    }

    /// Creates a default admin TeamMember for the current user.
    fn default_admin_member(&self, name: &str, added_at: &str) -> Result<TeamMember> {
        Ok(TeamMember {
            public_key: self.get_my_public_key()?,
            name: name.to_string(),
            role: TeamRole::Admin,
            added_at: added_at.to_string(),
        })
    }

    // =========================================================================
    // USER BLOB BACKUP (local teams)
    // =========================================================================

    /// Exports all teams for inclusion in the user blob.
    pub async fn export_local_teams_for_blob(
        &self,
    ) -> Result<Vec<crate::domain::blob::model::LocalTeamBackup>> {
        use crate::domain::blob::model::LocalTeamBackup;

        let secret_key = self.require_key()?;
        let rows = self.repo.get_all().await?;
        let mut backups = Vec::new();

        for row in rows {
            let team_id = &row.id;
            let Some(blob_content) = row.encrypted_blob.as_deref() else {
                log::warn!("[Teams] Skipping team {} for backup: no blob", team_id);
                continue;
            };

            let payload = match envelope::decrypt_team_blob(blob_content, &secret_key, None) {
                Ok(d) => d.payload,
                Err(e) => {
                    log::warn!("[Teams] Skipping team {} for backup: {}", team_id, e);
                    continue;
                }
            };

            backups.push(LocalTeamBackup {
                id: row.id,
                name: payload.name,
                description: payload.description,
                integrations: payload.integrations,
                servers: payload.servers,
                members: payload.members,
                created_at: row.created_at,
                updated_at: row.updated_at,
            });
        }

        Ok(backups)
    }

    /// Imports teams from the user blob backup.
    pub async fn import_local_teams_from_blob(
        &self,
        backups: Vec<crate::domain::blob::model::LocalTeamBackup>,
        creator_name: Option<&str>,
    ) -> Result<()> {
        for backup in backups {
            if self.repo.exists(&backup.id).await? {
                continue;
            }

            let members = if backup.members.is_empty() {
                vec![self.default_admin_member(
                    creator_name.unwrap_or_default(),
                    &Utc::now().to_rfc3339(),
                )?]
            } else {
                backup.members
            };

            let payload = envelope::TeamPayload {
                name: backup.name,
                description: backup.description,
                topic_id: None,
                integrations: backup.integrations,
                servers: backup.servers,
                members: members.clone(),
            };

            let (blob_content, _) = Self::create_initial_blob(&payload)?;

            self.repo
                .create_with_id(
                    &backup.id,
                    &backup.created_at,
                    &backup.updated_at,
                    Some(&blob_content),
                    None,
                )
                .await?;
        }

        Ok(())
    }
}
