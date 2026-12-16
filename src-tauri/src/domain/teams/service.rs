//! Team business logic service.

use sqlx::SqlitePool;

use super::control::op::{ControlOp, ControlOpKind};
use super::error::{Result, TeamError};
use super::model::{ServerStatus, Team, TeamMember, TeamRole};
use super::{control, crdt, crypto, envelope, repository::TeamRepository, sync};
use crate::domain::identity;

/// Service for team business logic.
pub struct TeamService {
    repo: TeamRepository,
    secret_key: Option<String>,
    /// Largest team blob a write that adds records may persist,
    /// [`sync::protocol::TEAM_BLOB_GROWTH_BUDGET_BYTES`] outside tests.
    growth_budget_bytes: usize,
}

/// Result of a blob rebuild: (blob_content, new_version).
pub type BlobUpdate = (String, u64);

/// Size policy of a team blob write (ADR 0024).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SizePolicy {
    /// Persisted whatever its size, so that a member removal, an incident declaration
    /// or a credential rotation is never refused.
    Unrefusable,
    /// A write that adds records to the team, refused past the growth budget.
    GrowthBudget,
}

/// Outcome of removing a member: the new team blob to broadcast, plus a one-shot
/// tombstone blob addressed to the removed member so they can authenticate their
/// own eviction.
pub struct RemovalUpdate {
    pub blob: BlobUpdate,
    pub tombstone: Option<BlobUpdate>,
    /// Signing identity of the removed member, the only peer the tombstone is served to.
    pub removed_signing_identity: String,
}

/// Info needed at startup to subscribe and announce teams via P2P.
pub struct TeamSyncInfo {
    pub trusted_genesis_hash: String,
    pub team_id: String,
    pub topic_id: String,
    pub version: u64,
    pub encrypted_blob: String,
}

/// Ed25519 data key for signing the next team blob (resolved once, then used to sign
/// both the blob and, on removal, the tombstone). `verifying_key` is the new data key
/// when rotating, it is also the `RotateDataKey` target carried into the control log.
struct SigningMaterial {
    signing_key: ed25519_dalek::SigningKey,
    verifying_key: ed25519_dalek::VerifyingKey,
}

/// The RFC 3339 instant `instant` rounded up to the minute, for a message that tells when
/// to try again, or `instant` itself when it does not parse.
fn minute_after(instant: &str) -> String {
    use chrono::Timelike;
    let Ok(parsed) = chrono::DateTime::parse_from_rfc3339(instant) else {
        return instant.to_string();
    };
    let rounded = if parsed.second() == 0 && parsed.nanosecond() == 0 {
        parsed
    } else {
        parsed + chrono::Duration::seconds(60 - i64::from(parsed.second()))
    };
    rounded.format("%Y-%m-%d %H:%M UTC").to_string()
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

    /// Creates a new TeamService without a pre-fetched key (for read-only / no-crypto operations).
    pub fn new(pool: SqlitePool) -> Self {
        Self {
            repo: TeamRepository::new(pool),
            secret_key: None,
            growth_budget_bytes: sync::protocol::TEAM_BLOB_GROWTH_BUDGET_BYTES,
        }
    }

    /// Creates a new TeamService with a pre-fetched secret key (avoids repeated keychain lookups).
    pub fn with_key(pool: SqlitePool, secret_key: String) -> Self {
        Self {
            repo: TeamRepository::new(pool),
            secret_key: Some(secret_key),
            growth_budget_bytes: sync::protocol::TEAM_BLOB_GROWTH_BUDGET_BYTES,
        }
    }

    /// Replaces the growth budget, so that a test stands past it without a multi-megabyte
    /// team.
    #[cfg(test)]
    pub(crate) fn with_growth_budget_bytes(mut self, bytes: usize) -> Self {
        self.growth_budget_bytes = bytes;
        self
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

    /// Saves a team received via an invitation (invitee side). `genesis_hash` pins the
    /// control-plane TOFU anchor (the founder's genesis op, derived by the caller from
    /// the authenticated invite blob via [`envelope::peek_genesis`]); it is the sole,
    /// mandatory anchor, without it the team could not be authenticated.
    pub async fn save_joined_team(
        &self,
        team_id: &str,
        blob: &str,
        genesis_hash: &str,
    ) -> Result<()> {
        let now = crate::infra::now_rfc3339();
        self.repo
            .create_with_id(team_id, &now, &now, Some(blob), Some(genesis_hash))
            .await?;
        self.repo.select_if_none(team_id).await
    }

    // =========================================================================
    // MEMBER MANAGEMENT
    // =========================================================================

    /// Removes a member from a team.
    /// Only admins can remove members. Cannot remove yourself.
    /// If the removed member was an admin, triggers a signing key rotation.
    /// The removal revokes trust in published site secrets, so it first waits for
    /// this device's publications in flight.
    pub async fn remove_member(&self, team_id: &str, public_key: &str) -> Result<RemovalUpdate> {
        // The lease is taken before the blob lock, like every trust-revoking change.
        let _publications =
            crate::domain::servers::deployment::secrets::lease::exclusive(team_id).await;
        let (_guard, decrypted) = self.lock_and_load_admin(team_id).await?;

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
        let removed_signing_identity = target.signing_identity.clone();

        if target_was_admin {
            Self::guard_last_admin(&decrypted.payload.members, public_key)?;
        }

        let mut payload = decrypted.payload.clone();
        payload.members.retain(|m| m.public_key != public_key);
        Self::record_member_removal(&mut payload)?;

        self.rebuild_blob_for_removal(
            team_id,
            &payload,
            &decrypted,
            public_key,
            removed_signing_identity,
            target_was_admin,
        )
        .await
    }

    /// Records a member removal in the credential-rotation state.
    ///
    /// Every removed member (admin **or** plain member, the outer blob envelope
    /// decrypts for all members) has already read every secret in the blob, and
    /// the signing-key rotation only revokes future *blob* access. So each removal
    /// advances the team's
    /// [rotation generation](envelope::TeamPayload::rotation_generation): every
    /// credential whose own `rotated_generation` is now behind it becomes
    /// **exposed** (derived at the IPC boundary), demanding re-rotation,
    /// provisioned servers over SSH, integration tokens manually. Unprovisioned
    /// servers, whose minted keypairs are not deployed anywhere yet, are
    /// regenerated in place here (no SSH).
    ///
    /// A credential added concurrently by an offline admin, absent from this
    /// view, needs no special handling here: once the blobs merge it is simply
    /// behind the (now higher) generation and therefore exposed, and if it is an
    /// unprovisioned server [`Self::regenerate_exposed_unprovisioned_servers`]
    /// (run on every merge) regenerates it.
    fn record_member_removal(payload: &mut envelope::TeamPayload) -> Result<()> {
        payload.rotation_generation += 1;
        Self::regenerate_exposed_unprovisioned_servers(payload)
    }

    /// Regenerates the in-blob keypairs of every **unprovisioned, exposed** server
    /// and advances it to the current generation. Idempotent and safe to run on
    /// every concurrent merge: a provisioned server (rotated over SSH) is left for
    /// the background task, and a server currently being provisioned is skipped so
    /// the regenerated keys can never diverge from the ones provisioning is
    /// deploying to the host.
    ///
    /// A server whose exposed secrets are already deployed on a live host/edge,
    /// a **materialized tunnel** (connector token) or a **cloud bootstrap key**
    /// (`initial_private_key`, authorized in the VPS's root account), has its
    /// regenerated managed/admin keypairs written here but is **not settled**: the
    /// live secret can only be revoked over the network, so the server stays
    /// exposed for the background task (`servers_needing_rotation`). The bootstrap
    /// key itself is never regenerated in-blob, it is rotated against the host.
    pub(crate) fn regenerate_exposed_unprovisioned_servers(
        payload: &mut envelope::TeamPayload,
    ) -> Result<()> {
        let generation = payload.rotation_generation;
        for server in &mut payload.servers {
            if server.is_exposed(generation)
                && server.managed_username.is_none()
                && server.status != ServerStatus::Provisioning
            {
                Self::regenerate_unprovisioned_server_keys(server)?;
                // Some exposed secrets of an unprovisioned server are already
                // deployed on a live host/edge and can only be revoked over the
                // network by the background task, so leave such a server exposed
                // for it instead of settling here:
                //   - a materialized tunnel still holds a live connector token;
                //   - a cloud server's bootstrap key (`initial_private_key`) is
                //     authorized in the VPS's root account.
                // A server with nothing deployed anywhere (a manual server, or a
                // cloud one whose bootstrap key is already gone) settles here.
                if !server.has_materialized_tunnel() && !server.has_exposed_bootstrap() {
                    server.rotated_generation = generation;
                    server.rotation_error = None;
                }
            }
        }
        Ok(())
    }

    /// Mints fresh `deploy` + `admin` keypairs for an unprovisioned server,
    /// replacing the ones a removed member already decrypted. Only the app-managed
    /// keypairs are touched; the provider bootstrap key (`initial_private_key`)
    /// stays, since it is the first-connection credential and provisioning still
    /// needs it.
    fn regenerate_unprovisioned_server_keys(server: &mut super::model::Server) -> Result<()> {
        if server.managed_private_key.is_some() || server.managed_public_key.is_some() {
            let managed = crate::infra::ssh::generate_ed25519_keypair()?;
            server.managed_private_key = Some(managed.private_openssh);
            server.managed_public_key = Some(managed.public_openssh);
        }
        if server.admin_private_key.is_some() || server.admin_public_key.is_some() {
            let admin = crate::infra::ssh::generate_ed25519_keypair()?;
            server.admin_private_key = Some(admin.private_openssh);
            server.admin_public_key = Some(admin.public_openssh);
        }
        Ok(())
    }

    /// Acknowledges that the exposed integration tokens have been re-issued
    /// out-of-band, advancing each to the current generation so the guide stops
    /// flagging them.
    ///
    /// Refuses while any **server** is still exposed: server SSH keys rotate
    /// automatically over SSH and the app observes their progress, so clearing the
    /// window before they finish would silently abandon a real revocation.
    /// Integration tokens are unverifiable by the app, so the acknowledgement *is*
    /// the admin's assertion that they re-issued them.
    pub async fn acknowledge_credential_rotation(&self, team_id: &str) -> Result<BlobUpdate> {
        let ((), blob_update) = self
            .mutate_as_admin(team_id, |payload, _| {
                let generation = payload.rotation_generation;
                if payload.servers.iter().any(|s| s.is_exposed(generation)) {
                    return Err(TeamError::InvalidInput(
                        "Server SSH-key rotations are still in progress or failed; let them finish or retry before marking the rotation complete".to_string(),
                    ));
                }
                for integration in &mut payload.integrations {
                    integration.rotated_generation = generation;
                }
                Ok(())
            })
            .await?;
        Ok(blob_update)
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
        let (_guard, decrypted) = self.lock_and_load_admin(team_id).await?;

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

    /// Updates a member's name and role.
    /// Only admins can update members.
    ///
    /// Mirrors the last-admin and rotation discipline of [`Self::update_member_role`]
    /// and [`Self::remove_member`]: demoting an admin folds to a `ChangeRole→Member`
    /// the control plane's last-admin guard rejects, so it is guarded here too, the
    /// team can never be left admin-less and the control log can never diverge from
    /// the payload. A demotion additionally rotates the team signing key, invalidating
    /// the one the demoted admin still holds.
    ///
    /// A member's age public key is deliberately **not** mutable here. `signing_identity`
    /// is HKDF-derived from the member's own age *private* key, which an admin never
    /// holds, so an admin-driven re-key could only ever carry the *old* signing identity
    ///, the re-keyed member would then fail the fold's authority check ([`control`]).
    /// Replacing a lost or compromised key is done through [`Self::remove_member`] plus a
    /// fresh invitation, the only path that pins the new `signing_identity` at join.
    pub async fn update_member(
        &self,
        team_id: &str,
        public_key: &str,
        name: &str,
        role: TeamRole,
    ) -> Result<(TeamMember, BlobUpdate)> {
        let (_guard, decrypted) = self.lock_and_load_admin(team_id).await?;

        let member = decrypted
            .payload
            .members
            .iter()
            .find(|m| m.public_key == public_key)
            .ok_or_else(|| TeamError::MemberNotFound(public_key.to_string()))?;
        let demoting = member.role == TeamRole::Admin && role == TeamRole::Member;

        if demoting {
            Self::guard_last_admin(&decrypted.payload.members, public_key)?;
        }

        let mut payload = decrypted.payload.clone();
        let m = Self::find_member_mut(&mut payload, public_key)?;
        m.name = name.to_string();
        m.role = role;
        let updated_member = m.clone();

        let blob_update = if demoting {
            self.rebuild_blob_with_rotation(team_id, &payload, &decrypted)
                .await?
        } else {
            self.rebuild_blob(team_id, &payload, &decrypted).await?
        };
        Ok((updated_member, blob_update))
    }

    /// Adds a member to a team. Re-reads the current blob under the per-team lock
    /// so the rebuild base is never a stale snapshot raced by another mutation.
    pub async fn add_member(
        &self,
        team_id: &str,
        public_key: &str,
        signing_identity: &str,
        name: &str,
        role: TeamRole,
    ) -> Result<(TeamMember, BlobUpdate)> {
        let (_guard, decrypted) = self.lock_and_load_admin(team_id).await?;

        let mut payload = decrypted.payload.clone();
        if payload.members.iter().any(|m| m.public_key == public_key) {
            return Err(TeamError::MemberAlreadyExists(public_key.to_string()));
        }

        let member = TeamMember {
            public_key: public_key.to_string(),
            name: name.to_string(),
            role,
            added_at: crate::infra::now_rfc3339(),
            signing_identity: signing_identity.to_string(),
        };
        payload.members.push(member.clone());

        let blob_update = self
            .rebuild_blob_internal(
                team_id,
                &payload,
                &decrypted,
                false,
                SizePolicy::GrowthBudget,
            )
            .await?;
        Ok((member, blob_update))
    }

    // =========================================================================
    // PRIVATE HELPERS
    // =========================================================================

    /// Single entry point for every admin blob mutation: acquires the per-team
    /// blob lock, loads the decrypted payload, and asserts admin rights. Holding
    /// the lock across the read serializes the whole read-modify-write so two
    /// concurrent mutators can't both read version N and both mint N+1 (the
    /// lost update); the version lives inside the encrypted blob, so there is no
    /// SQL-level CAS to lean on.
    ///
    /// The returned guard MUST stay bound (as `_guard`) until the rebuild/persist
    /// completes, dropping it early reopens the race window.
    async fn lock_and_load_admin(
        &self,
        team_id: &str,
    ) -> Result<(tokio::sync::OwnedMutexGuard<()>, envelope::DecryptedTeam)> {
        let guard = super::blob_lock::lock(team_id).await;
        let decrypted = self.get_team_payload(team_id).await?;
        #[cfg(test)]
        super::blob_lock::test_pause(team_id).await;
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

    fn too_large_to_synchronize() -> TeamError {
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

    /// Creates a fresh data key + initial blob (version 1).
    /// Returns `(blob_content, genesis_hash)`, the genesis hash being the pinned
    /// control-plane TOFU anchor for the new team.
    ///
    /// The control log is seeded with the **genesis** op (the founder self-adds as
    /// admin, signed by their individual `creator_signing_key`, the TOFU anchor of
    /// the control plane, design §5.1) immediately followed by a `RotateDataKey`
    /// establishing the freshly minted team data key. Both are produced via the same
    /// [`Self::extend_control_log`] assembly point as every later mutation (the
    /// empty→{founder} diff yields the parentless self-signed genesis; the
    /// `rotate_data_key` argument appends the initial `RotateDataKey`). Seeding the
    /// rotation here makes [`control::fold`]'s `data_key()` the sole source of truth for
    /// the key that signs the payload from creation onward.
    fn create_initial_blob(
        payload: &envelope::TeamPayload,
        creator_signing_key: &ed25519_dalek::SigningKey,
    ) -> Result<(String, String)> {
        let (signing_key, verifying_key) = crypto::generate_signing_keypair()?;
        let vk_b64 = crypto::verifying_key_to_base64(&verifying_key);

        let control_log = Self::extend_control_log(
            &[],
            &[],
            &payload.members,
            Some(&vk_b64),
            creator_signing_key,
        );
        // The genesis hash is the control-plane TOFU anchor pinned for this team.
        let genesis_hash = control::fold::genesis(&control_log)
            .ok_or_else(|| TeamError::Crdt("genesis op missing from initial control log".into()))?
            .id()
            .to_hex();

        let snapshot = crdt::snapshot_from_payload(payload)?;
        let blob_content = envelope::create_team_blob(
            &payload.members,
            &snapshot,
            &envelope::BlobAuthority {
                signing_key: &signing_key,
                control_log: &control_log,
                version: 1,
            },
        )?;

        Ok((blob_content, genesis_hash))
    }

    /// The control plane's single op-production point. Given the existing `base` log
    /// and the member set before/after a mutation, it derives the membership ops
    /// (`AddMember`/`RemoveMember`/`ChangeRole`, [`Self::membership_diff`]) plus an
    /// optional `RotateDataKey`, and appends each, extending the log's current heads,
    /// signed by `author_sk` (the acting member's control-plane identity). Deriving
    /// the ops from the member-set diff keeps every mutation (and the genesis) on one
    /// code path. The genesis falls out naturally: `old = []` → a single parentless
    /// self-signed `AddMember`.
    ///
    /// The produced log is the authority source from the P2.3a cutover on: decrypt
    /// folds it ([`control::fold::resolve`]) for the current data key + role. The parity
    /// tests still validate it against the data plane on the write path.
    fn extend_control_log(
        base: &[ControlOp],
        old_members: &[TeamMember],
        new_members: &[TeamMember],
        rotate_data_key: Option<&str>,
        author_sk: &ed25519_dalek::SigningKey,
    ) -> Vec<ControlOp> {
        let mut log = base.to_vec();
        let kinds = Self::membership_diff(old_members, new_members)
            .into_iter()
            .chain(rotate_data_key.map(|vk| ControlOpKind::RotateDataKey {
                new_team_vk: vk.to_string(),
            }));
        for kind in kinds {
            let parents = control::fold::heads(&log);
            log.push(ControlOp::signed(kind, parents, author_sk));
        }
        log
    }

    /// The control ops that transform `old` into `new` (keyed by age public key),
    /// in a deterministic order (removals, then changes/adds by public key). A pure
    /// id change is a re-pin (`AddMember`, which also carries the role); a role-only
    /// change is a `ChangeRole`.
    fn membership_diff(old: &[TeamMember], new: &[TeamMember]) -> Vec<ControlOpKind> {
        use std::collections::BTreeMap;
        let old_by: BTreeMap<&str, &TeamMember> =
            old.iter().map(|m| (m.public_key.as_str(), m)).collect();
        let new_by: BTreeMap<&str, &TeamMember> =
            new.iter().map(|m| (m.public_key.as_str(), m)).collect();

        let mut ops = Vec::new();
        for pk in old_by.keys() {
            if !new_by.contains_key(pk) {
                ops.push(ControlOpKind::RemoveMember {
                    public_key: (*pk).to_string(),
                });
            }
        }
        for (pk, m) in &new_by {
            match old_by.get(pk) {
                None => ops.push(ControlOpKind::AddMember {
                    public_key: m.public_key.clone(),
                    signing_identity: m.signing_identity.clone(),
                    role: m.role,
                }),
                Some(prev) if prev.signing_identity != m.signing_identity => {
                    ops.push(ControlOpKind::AddMember {
                        public_key: m.public_key.clone(),
                        signing_identity: m.signing_identity.clone(),
                        role: m.role,
                    });
                }
                Some(prev) if prev.role != m.role => ops.push(ControlOpKind::ChangeRole {
                    public_key: m.public_key.clone(),
                    role: m.role,
                }),
                Some(_) => {}
            }
        }
        ops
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

    /// Rebuilds the team blob with updated payload, saves to DB.
    /// Returns (blob_content, new_version) for sync broadcast.
    async fn rebuild_blob(
        &self,
        team_id: &str,
        payload: &envelope::TeamPayload,
        decrypted: &envelope::DecryptedTeam,
    ) -> Result<BlobUpdate> {
        self.rebuild_blob_internal(team_id, payload, decrypted, false, SizePolicy::Unrefusable)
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
        self.rebuild_blob_internal(team_id, payload, decrypted, true, SizePolicy::Unrefusable)
            .await
    }

    /// Resolves the data key for the next blob, rotating it when `rotate_key` is set
    /// (an admin was removed or demoted, so the old signing key must be invalidated).
    /// A rotation mints a fresh keypair whose verifying key the caller emits as a
    /// `RotateDataKey` control op, its authority, no longer a key-chain certificate.
    fn resolve_signing_material(
        decrypted: &envelope::DecryptedTeam,
        rotate_key: bool,
    ) -> Result<SigningMaterial> {
        if rotate_key {
            let (new_sk, new_vk) = crypto::generate_signing_keypair()?;
            Ok(SigningMaterial {
                signing_key: new_sk,
                verifying_key: new_vk,
            })
        } else {
            Ok(SigningMaterial {
                signing_key: crypto::signing_key_from_base64(decrypted.require_signing_key()?)?,
                verifying_key: crypto::verifying_key_from_base64(&decrypted.team_verifying_key)?,
            })
        }
    }

    /// Builds and persists the next team blob under an already-resolved authority:
    /// signing key, control log and version. Shared by the normal rebuild and the
    /// removal rebuild (which also needs the resolved keys to additionally sign a
    /// tombstone).
    ///
    /// `base_snapshot` is the current blob's Loro snapshot; the target `payload`
    /// is applied *onto* it so the CRDT op history carries forward and remote
    /// peers merge the result against their own concurrent edits.
    ///
    /// Once the carried-forward history outgrows the retention threshold the
    /// snapshot is compacted ([`crdt::compact_if_oversized`]) before signing,
    /// bounding the otherwise-unbounded blob growth of a long-lived team. The
    /// compacted snapshot keeps the same version, so this mutation's version bump
    /// still propagates it to peers (they adopt and shrink); only a peer staler
    /// than the retained window must re-onboard.
    ///
    /// With [`SizePolicy::GrowthBudget`], a blob past the growth budget is refused
    /// before anything is persisted.
    async fn build_and_persist_blob(
        &self,
        team_id: &str,
        payload: &envelope::TeamPayload,
        base_snapshot: &[u8],
        authority: &envelope::BlobAuthority<'_>,
        policy: SizePolicy,
    ) -> Result<String> {
        let new_blob = self.build_blob(payload, base_snapshot, authority, policy)?;
        self.repo.update_blob(team_id, &new_blob).await?;
        Ok(new_blob)
    }

    /// Builds the next team blob as [`Self::build_and_persist_blob`] does, without
    /// persisting it.
    fn build_blob(
        &self,
        payload: &envelope::TeamPayload,
        base_snapshot: &[u8],
        authority: &envelope::BlobAuthority<'_>,
        policy: SizePolicy,
    ) -> Result<String> {
        let snapshot = crdt::apply_onto(base_snapshot, payload)?;
        let snapshot = crdt::compact_if_oversized(&snapshot)?;
        let new_blob = envelope::create_team_blob(&payload.members, &snapshot, authority)?;
        if policy == SizePolicy::GrowthBudget && new_blob.len() > self.growth_budget_bytes {
            return Err(Self::too_large_to_synchronize());
        }
        Ok(new_blob)
    }

    /// Extends the carried control log with the ops for this mutation: the
    /// member-set diff (decrypted → target `payload`), plus a `RotateDataKey` for the
    /// freshly minted key when the data key is being rotated. Authored by the current
    /// user's control-plane identity. The single seam both rebuild paths share.
    fn next_control_log(
        &self,
        payload: &envelope::TeamPayload,
        decrypted: &envelope::DecryptedTeam,
        material: &SigningMaterial,
        rotate_key: bool,
    ) -> Result<Vec<ControlOp>> {
        let author_sk = self.get_my_signing_keypair()?;
        let rotate_data_key =
            rotate_key.then(|| crypto::verifying_key_to_base64(&material.verifying_key));
        Ok(Self::extend_control_log(
            &decrypted.control_log,
            &decrypted.payload.members,
            &payload.members,
            rotate_data_key.as_deref(),
            &author_sk,
        ))
    }

    async fn rebuild_blob_internal(
        &self,
        team_id: &str,
        payload: &envelope::TeamPayload,
        decrypted: &envelope::DecryptedTeam,
        rotate_key: bool,
        policy: SizePolicy,
    ) -> Result<BlobUpdate> {
        let material = Self::resolve_signing_material(decrypted, rotate_key)?;
        let new_version = decrypted.version + 1;
        let control_log = self.next_control_log(payload, decrypted, &material, rotate_key)?;
        let new_blob = self
            .build_and_persist_blob(
                team_id,
                payload,
                &decrypted.snapshot,
                &envelope::BlobAuthority {
                    signing_key: &material.signing_key,
                    control_log: &control_log,
                    version: new_version,
                },
                policy,
            )
            .await?;

        Ok((new_blob, new_version))
    }

    /// Rebuilds the team blob after a member removal and additionally produces a
    /// tombstone blob addressed to the removed member.
    ///
    /// The blob and the tombstone are written in one transaction, so that no removal
    /// persists without its tombstone, and a failure to record the tombstone fails the
    /// removal as a failure to write the blob does. The sync layer serves the tombstone to
    /// the removed member alone and announces it again while it waits, across restarts of
    /// this device, until its retention ends. A member offline beyond that keeps a stale
    /// local copy until they leave manually (the listener never deletes a team from an
    /// unauthenticated frame).
    async fn rebuild_blob_for_removal(
        &self,
        team_id: &str,
        payload: &envelope::TeamPayload,
        decrypted: &envelope::DecryptedTeam,
        removed_pubkey: &str,
        removed_signing_identity: String,
        rotate_key: bool,
    ) -> Result<RemovalUpdate> {
        let material = Self::resolve_signing_material(decrypted, rotate_key)?;
        let new_version = decrypted.version + 1;
        let control_log = self.next_control_log(payload, decrypted, &material, rotate_key)?;
        let authority = envelope::BlobAuthority {
            signing_key: &material.signing_key,
            control_log: &control_log,
            version: new_version,
        };
        let new_blob = self.build_blob(
            payload,
            &decrypted.snapshot,
            &authority,
            SizePolicy::Unrefusable,
        )?;

        // The tombstone carries the post-removal log (it includes the RemoveMember),
        // so a removed member authenticates their own eviction from the DAG fold.
        let tombstone = envelope::create_tombstone_blob(
            removed_pubkey,
            &payload.members,
            &payload.name,
            &authority,
        )?;

        // The blob and its tombstone are written together, so that a restart of this device
        // still serves the tombstone to every device of the removed member until its
        // retention ends.
        let now = chrono::Utc::now();
        let recorded = super::model::TombstoneRow {
            blob_hash: crypto::sha256_hex(tombstone.as_bytes()),
            team_id: team_id.to_string(),
            recipient: removed_signing_identity.clone(),
            blob: tombstone.clone(),
            version: new_version as i64,
            expires_at: super::sync::blob_transfer::tombstone_expiry(now),
        };
        self.repo
            .write_removal(team_id, &new_blob, &recorded, &now.to_rfc3339())
            .await?;

        Ok(RemovalUpdate {
            blob: (new_blob, new_version),
            tombstone: Some((tombstone, new_version)),
            removed_signing_identity,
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

    fn get_my_public_key(&self) -> Result<String> {
        let private_key = self.require_key()?;
        identity::service::derive_public_key(&private_key)
            .map_err(|e| TeamError::Identity(e.to_string()))
    }

    /// The control-plane signing keypair derived from an age private key, the
    /// mnemonic-restorable per-member identity (HKDF seed via
    /// [`identity::service::derive_signing_identity_seed`], then the Ed25519 builder),
    /// so it follows the user across devices. The single derivation point for the
    /// control plane's authoring key; its public half is the pinned
    /// [`TeamMember::signing_identity`].
    pub(crate) fn signing_keypair_from_secret(
        age_secret: &str,
    ) -> Result<ed25519_dalek::SigningKey> {
        let seed = identity::service::derive_signing_identity_seed(age_secret)
            .map_err(|e| TeamError::Identity(e.to_string()))?;
        Ok(crypto::signing_keypair_from_seed(&seed).0)
    }

    /// The current user's control-plane signing keypair (see
    /// [`Self::signing_keypair_from_secret`]).
    fn get_my_signing_keypair(&self) -> Result<ed25519_dalek::SigningKey> {
        Self::signing_keypair_from_secret(&self.require_key()?)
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
            let Some(trusted_genesis_hash) = row.trusted_genesis_hash else {
                log::warn!(
                    "[Teams] Skipping team {} for backup: no genesis anchor",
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
                trusted_genesis_hash,
                peers,
                created_at: row.created_at,
                updated_at: row.updated_at,
            });
        }

        Ok(backups)
    }

    /// Imports teams from the user blob backup.
    /// Stores the raw encrypted blob as-is; team data is read from it on demand.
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

            // Store the raw blob as-is (preserves topic_id, signing keys, etc.) and pin
            // the genesis anchor carried in the backup (the user's own trusted data) so
            // remote-frame authentication works after import on a new device.
            self.repo
                .create_with_id(
                    &backup.id,
                    &backup.created_at,
                    &backup.updated_at,
                    Some(&backup.encrypted_blob),
                    Some(&backup.trusted_genesis_hash),
                )
                .await?;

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

#[cfg(test)]
mod tests;
