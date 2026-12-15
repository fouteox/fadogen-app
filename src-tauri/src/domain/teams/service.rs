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
mod rotation_tests {
    use super::TeamService;
    use crate::domain::identity::service::derive_public_key;
    use crate::domain::integrations::model::IntegrationType;
    use crate::domain::teams::crdt;
    use crate::domain::teams::crypto;
    use crate::domain::teams::envelope::TeamPayload;
    use crate::domain::teams::error::TeamError;
    use crate::domain::teams::model::{Integration, Server, ServerStatus, TeamRole};
    use sqlx::sqlite::SqlitePoolOptions;

    fn integration(id: &str, rotated_generation: u64) -> Integration {
        Integration {
            id: id.to_string(),
            provider: IntegrationType::DigitalOcean,
            credentials: "{}".to_string(),
            created_at: "2025-01-01T00:00:00Z".to_string(),
            rotated_generation,
            rotation: None,
        }
    }

    /// A server whose `managed_username` is `Some` exactly when `provisioned`, last
    /// rotated at `rotated_generation`. Its app-managed keypairs are unique strings
    /// so a regeneration is observable.
    fn server(id: &str, provisioned: bool, rotated_generation: u64) -> Server {
        Server {
            id: id.to_string(),
            name: id.to_string(),
            provider: None,
            ip: "203.0.113.1".to_string(),
            status: if provisioned {
                ServerStatus::Ready
            } else {
                ServerStatus::Created
            },
            provider_server_id: None,
            integration_id: None,
            provisioning_integration_id: None,
            provider_ssh_key_id: None,
            username: Some("root".to_string()),
            port: Some(22),
            password: None,
            sudo_password: None,
            initial_private_key: None,
            initial_agent_public_key: None,
            managed_username: provisioned.then(|| "deploy".to_string()),
            managed_private_key: Some(format!("PRIV-{id}")),
            managed_public_key: Some(format!("PUB-{id}")),
            admin_private_key: Some(format!("ADMIN-{id}")),
            admin_public_key: Some(format!("ADMINPUB-{id}")),
            tunnel: None,
            dns_providers: vec![],
            rotated_generation,
            rotation_in_progress: false,
            rotation_error: None,
            previous_initial_public: None,
            previous_managed_public: None,
            previous_admin_public: None,
            rotation: None,
            created_at: "2025-01-01T00:00:00Z".to_string(),
        }
    }

    fn payload(integrations: Vec<Integration>) -> TeamPayload {
        TeamPayload {
            deployment_sites: vec![],
            site_secret_emissions: vec![],
            site_secret_incidents: vec![],
            retired_integrations: vec![],
            name: "T".to_string(),
            description: None,
            topic_id: None,
            integrations,
            servers: vec![],
            members: vec![],
            rotation_generation: 0,
        }
    }

    // ---- Generation model: removal advances the generation; exposure is derived ----

    /// A removal advances the generation and exposes every credential behind it:
    /// integration tokens and provisioned servers stay exposed (rotated elsewhere),
    /// while an unprovisioned server is regenerated in-blob and caught up.
    #[test]
    fn removal_advances_generation_and_handles_servers() {
        let mut p = payload(vec![integration("tok", 0)]);
        p.servers.push(server("prov", true, 0));
        p.servers.push(server("unprov", false, 0));
        let old_unprov_key = p.servers[1].admin_private_key.clone();

        TeamService::record_member_removal(&mut p).unwrap();

        assert_eq!(p.rotation_generation, 1);
        assert!(
            p.integrations[0].is_exposed(1),
            "the token is exposed by the removal"
        );
        let prov = p.servers.iter().find(|s| s.id == "prov").unwrap();
        assert!(
            prov.is_exposed(1),
            "a provisioned server stays exposed (rotated over SSH)"
        );
        let unprov = p.servers.iter().find(|s| s.id == "unprov").unwrap();
        assert!(
            !unprov.is_exposed(1),
            "an unprovisioned server is regenerated and caught up"
        );
        assert_eq!(unprov.rotated_generation, 1);
        assert!(
            unprov.admin_private_key != old_unprov_key,
            "its in-blob keys were regenerated"
        );
    }

    /// A NEW removal re-exposes an already-settled credential: the generation only
    /// ever grows, so a freshly-rotated (`Done`) credential a removed member may
    /// have synced is rotated again, there is no LWW "re-flag" that can no-op.
    /// [scenario #2]
    #[test]
    fn a_new_removal_re_exposes_a_settled_credential() {
        let mut p = payload(vec![integration("tok", 1)]);
        p.rotation_generation = 1;
        p.servers.push(server("prov", true, 1)); // settled at gen 1
        assert!(!p.servers[0].is_exposed(1) && !p.integrations[0].is_exposed(1));

        TeamService::record_member_removal(&mut p).unwrap();

        assert_eq!(p.rotation_generation, 2);
        assert!(p.servers[0].is_exposed(2), "the server re-exposes");
        assert!(p.integrations[0].is_exposed(2), "the token re-exposes");
    }

    /// The merge reconcile regenerates an unprovisioned server that arrives exposed
    /// (created concurrently with the removal). Also closes #1: exposure is the
    /// generation comparison, with no flag an acknowledge could clear to gate it.
    /// [scenario S1 core]
    #[test]
    fn reconcile_regenerates_a_merged_in_unprovisioned_server() {
        let mut p = payload(vec![]);
        p.rotation_generation = 1;
        p.servers.push(server("X", false, 0)); // born gen 0, exposed at gen 1
        let exposed_key = p.servers[0].admin_private_key.clone();

        TeamService::regenerate_exposed_unprovisioned_servers(&mut p).unwrap();

        assert!(!p.servers[0].is_exposed(1));
        assert_eq!(p.servers[0].rotated_generation, 1);
        assert!(p.servers[0].admin_private_key != exposed_key);
    }

    /// The merge reconcile regenerates an exposed unprovisioned server's SSH keys
    /// but does NOT settle one whose tunnel is **materialized**: its live connector
    /// token (a removed member decrypted it) can only be torn down at Cloudflare by
    /// the background task, so it stays exposed for it. [scenario K]
    #[test]
    fn reconcile_does_not_settle_a_materialized_tunnel_server() {
        use crate::domain::teams::model::ServerTunnel;
        let mut p = payload(vec![]);
        p.rotation_generation = 1;
        let mut s = server("mat", false, 0); // unprovisioned, born gen 0, exposed at 1
        s.tunnel = Some(ServerTunnel {
            integration_id: "int-cf".to_string(),
            zone_id: "z".to_string(),
            zone_name: "example.com".to_string(),
            ssh_subdomain: "ssh".to_string(),
            tunnel_id: Some("tid".to_string()),
            tunnel_token: Some("tok".to_string()),
            dns_record_id: Some("rec".to_string()),
            previous_tunnel_id: None,
            previous_tunnel_token: None,
        });
        let old_key = s.admin_private_key.clone();
        p.servers.push(s);

        TeamService::regenerate_exposed_unprovisioned_servers(&mut p).unwrap();

        // SSH keys are still regenerated (the removed member decrypted them too)…
        assert!(p.servers[0].admin_private_key != old_key);
        // …but the server is NOT settled, its materialized tunnel token is still
        // live and the background task must tear it down first.
        assert!(
            p.servers[0].is_exposed(1),
            "a materialized-tunnel server stays exposed for the tunnel-teardown task"
        );
        assert_eq!(p.servers[0].rotated_generation, 0);
    }

    /// The merge reconcile regenerates an exposed unprovisioned **cloud** server's
    /// managed/admin keys but does NOT settle one whose **bootstrap key**
    /// (`initial_private_key`, authorized in root's account on the live VPS) is
    /// still present: that key can only be revoked over the network by the
    /// background task, so the server stays exposed for it. The bootstrap key
    /// itself is preserved in-blob (provisioning needs it / the network rotation
    /// reads it). [Phase D, residual #6 bootstrap]
    #[test]
    fn reconcile_does_not_settle_an_exposed_bootstrap_server() {
        let mut p = payload(vec![]);
        p.rotation_generation = 1;
        // Unprovisioned cloud server: bootstrap key present, born gen 0, exposed.
        let mut s = server("cloud", false, 0);
        s.provider = Some(IntegrationType::DigitalOcean);
        s.initial_private_key = Some("BOOTSTRAP-OLD".to_string());
        let old_admin = s.admin_private_key.clone();
        p.servers.push(s);

        TeamService::regenerate_exposed_unprovisioned_servers(&mut p).unwrap();

        // The (not-yet-deployed) managed/admin keys are still regenerated…
        assert!(p.servers[0].admin_private_key != old_admin);
        // …the bootstrap key is left for the network rotation to read & rotate…
        assert_eq!(
            p.servers[0].initial_private_key.as_deref(),
            Some("BOOTSTRAP-OLD"),
            "the bootstrap key is never regenerated in-blob"
        );
        // …and the server stays exposed for the background bootstrap rotation.
        assert!(
            p.servers[0].is_exposed(1),
            "an exposed-bootstrap server stays exposed for the network task"
        );
        assert_eq!(p.servers[0].rotated_generation, 0);
    }

    /// A manual unprovisioned server (no bootstrap key, agent or password auth)
    /// has nothing deployed on a host, so the reconcile regenerates its
    /// managed/admin keys AND settles it in-blob: there is no live SSH key to
    /// revoke over the network. (Its `password`/`sudo_password`, if any, are the
    /// user's own credential, a documented Phase D residual, not auto-rotated.)
    #[test]
    fn reconcile_settles_a_manual_unprovisioned_server() {
        let mut p = payload(vec![]);
        p.rotation_generation = 1;
        let mut s = server("manual", false, 0); // provider None, no initial_private_key
        s.password = Some("hunter2".to_string());
        s.sudo_password = Some("hunter2".to_string());
        let old_admin = s.admin_private_key.clone();
        p.servers.push(s);

        TeamService::regenerate_exposed_unprovisioned_servers(&mut p).unwrap();

        assert!(p.servers[0].admin_private_key != old_admin);
        assert!(
            !p.servers[0].is_exposed(1),
            "a manual server with nothing deployed settles in-blob"
        );
        assert_eq!(p.servers[0].rotated_generation, 1);
    }

    /// The merge reconcile leaves a PROVISIONED exposed server for the SSH rotation
    /// (it must not regenerate in-blob keys that aren't on the host).
    #[test]
    fn reconcile_leaves_provisioned_servers_for_ssh() {
        let mut p = payload(vec![]);
        p.rotation_generation = 1;
        p.servers.push(server("prov", true, 0));
        let key = p.servers[0].admin_private_key.clone();

        TeamService::regenerate_exposed_unprovisioned_servers(&mut p).unwrap();

        assert!(
            p.servers[0].is_exposed(1),
            "still exposed; rotated over SSH, not in-blob"
        );
        assert_eq!(p.servers[0].admin_private_key, key);
    }

    /// A server born at the current generation (added by a remaining admin AFTER
    /// the removal) is never falsely rotated, exposure is the generation
    /// comparison, not a window flag, so it is independent of the merge path.
    /// [scenario #10]
    #[test]
    fn reconcile_never_over_rotates_a_server_born_at_the_current_generation() {
        let mut p = payload(vec![]);
        p.rotation_generation = 1;
        p.servers.push(server("born-now", false, 1)); // rotated_generation == gen
        let key = p.servers[0].admin_private_key.clone();

        TeamService::regenerate_exposed_unprovisioned_servers(&mut p).unwrap();

        assert!(!p.servers[0].is_exposed(1));
        assert_eq!(
            p.servers[0].admin_private_key, key,
            "a born-current server is not regenerated"
        );
    }

    /// A server being provisioned is skipped by the reconcile so the regenerated
    /// keys can never diverge from the ones provisioning is deploying to the host.
    /// [scenario #4]
    #[test]
    fn reconcile_skips_a_server_being_provisioned() {
        let mut p = payload(vec![]);
        p.rotation_generation = 1;
        let mut s = server("provisioning", false, 0);
        s.status = ServerStatus::Provisioning;
        p.servers.push(s);
        let key = p.servers[0].admin_private_key.clone();

        TeamService::regenerate_exposed_unprovisioned_servers(&mut p).unwrap();

        assert_eq!(
            p.servers[0].admin_private_key, key,
            "mid-provisioning keys are left intact"
        );
        assert!(
            p.servers[0].is_exposed(1),
            "it stays exposed (SSH-rotated after provisioning)"
        );
    }

    /// Headline scenario S1, end-to-end at the CRDT layer: admin A's removal
    /// advances the generation on one branch; offline admin B adds an unprovisioned
    /// server X on a concurrent branch. The merge keeps X and the advanced
    /// generation, so X arrives exposed and the reconcile rotates its keys.
    #[test]
    fn s1_concurrent_server_add_during_removal_is_rotated_on_merge() {
        use crate::domain::teams::crdt::Causality;
        let base = crdt::snapshot_from_payload(&payload(vec![])).unwrap();

        let mut pa = crdt::hydrate(&base).unwrap();
        TeamService::record_member_removal(&mut pa).unwrap();
        let snap_a = crdt::apply_onto(&base, &pa).unwrap();

        let mut pb = crdt::hydrate(&base).unwrap();
        pb.servers.push(server("X", false, 0));
        let exposed_key = pb.servers[0].admin_private_key.clone();
        let snap_b = crdt::apply_onto(&base, &pb).unwrap();

        assert_eq!(
            crdt::compare(&snap_a, &snap_b).unwrap(),
            Causality::Concurrent
        );

        let merged = crdt::merge(&snap_a, &snap_b).unwrap().snapshot().unwrap();
        let mut mp = crdt::hydrate(&merged).unwrap();
        assert_eq!(
            mp.rotation_generation, 1,
            "the removal's generation survives the merge"
        );
        assert!(
            mp.servers[0].is_exposed(1),
            "X arrives exposed (born gen 0 < gen 1)"
        );

        TeamService::regenerate_exposed_unprovisioned_servers(&mut mp).unwrap();
        assert!(!mp.servers[0].is_exposed(1));
        assert!(
            mp.servers[0].admin_private_key != exposed_key,
            "X's exposed key is rotated by the merge-time reconcile"
        );
    }

    /// Two CONCURRENT removals each regenerate an unprovisioned server's keys; the
    /// generation counter accumulates to 2 on merge, so the server, rotated at
    /// generation 1, re-exposes and a fresh key (one neither concurrent removal
    /// produced) is minted, cutting off a member removed by the *other* removal.
    /// [scenario #7]
    #[test]
    fn s7_concurrent_unprovisioned_regen_re_exposes_on_merge() {
        let mut basep = payload(vec![]);
        basep.servers.push(server("X", false, 0));
        let base = crdt::snapshot_from_payload(&basep).unwrap();

        let mut pa = crdt::hydrate(&base).unwrap();
        TeamService::record_member_removal(&mut pa).unwrap();
        let snap_a = crdt::apply_onto(&base, &pa).unwrap();
        let key_a = crdt::hydrate(&snap_a).unwrap().servers[0]
            .admin_private_key
            .clone();

        let mut pb = crdt::hydrate(&base).unwrap();
        TeamService::record_member_removal(&mut pb).unwrap();
        let snap_b = crdt::apply_onto(&base, &pb).unwrap();

        let merged = crdt::merge(&snap_a, &snap_b).unwrap().snapshot().unwrap();
        let mut mp = crdt::hydrate(&merged).unwrap();
        assert_eq!(
            mp.rotation_generation, 2,
            "two concurrent removals accumulate to generation 2"
        );
        assert!(
            mp.servers[0].is_exposed(2),
            "the server rotated at gen 1 re-exposes at gen 2"
        );

        TeamService::regenerate_exposed_unprovisioned_servers(&mut mp).unwrap();
        assert!(!mp.servers[0].is_exposed(2));
        assert!(
            mp.servers[0].admin_private_key != key_a,
            "a fresh key is minted on merge, not one a removed member synced"
        );
    }

    /// A concurrent acknowledge cannot defeat a concurrent NEW removal: branch A
    /// settles a token to the current generation while branch B's removal advances
    /// it; the merge accumulates, leaving the token behind (exposed) again.
    /// [scenario #3]
    #[test]
    fn s3_concurrent_acknowledge_does_not_defeat_a_new_removal() {
        let mut basep = payload(vec![integration("tok", 0)]);
        basep.rotation_generation = 1;
        let base = crdt::snapshot_from_payload(&basep).unwrap();

        // A: acknowledge → token caught up to gen 1.
        let mut pa = crdt::hydrate(&base).unwrap();
        pa.integrations[0].rotated_generation = pa.rotation_generation;
        let snap_a = crdt::apply_onto(&base, &pa).unwrap();

        // B (concurrent): a new removal → gen 2.
        let mut pb = crdt::hydrate(&base).unwrap();
        TeamService::record_member_removal(&mut pb).unwrap();
        let snap_b = crdt::apply_onto(&base, &pb).unwrap();

        let merged =
            crdt::hydrate(&crdt::merge(&snap_a, &snap_b).unwrap().snapshot().unwrap()).unwrap();
        assert_eq!(merged.rotation_generation, 2);
        assert!(
            merged.integrations[0].is_exposed(2),
            "the token re-exposes despite the concurrent acknowledge"
        );
    }

    /// End-to-end through the service + DB: removing a member advances the
    /// generation (exposing the token and the provisioned server); acknowledge
    /// refuses while the server is still exposed; once the server is rotated,
    /// acknowledge settles the token. Covers the `remove_member` →
    /// `record_member_removal` wiring and `acknowledge_credential_rotation`.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn removal_exposes_credentials_then_acknowledge_settles_tokens() {
        let dir = tempfile::tempdir().expect("temp dir");
        let db_path = dir.path().join("fadogen-test.sqlite");
        let url = format!("sqlite:{}?mode=rwc", db_path.display());
        let pool = SqlitePoolOptions::new()
            .max_connections(5)
            .connect(&url)
            .await
            .expect("connect temp sqlite");
        sqlx::migrate!().run(&pool).await.expect("run migrations");

        let secret = crypto::test_helpers::generate_secret_key();
        let creator_pk = derive_public_key(&secret).expect("derive public key");
        let team_id = uuid::Uuid::new_v4().to_string();
        let mut tx = pool.begin().await.unwrap();
        let creator_sk = TeamService::signing_keypair_from_secret(&secret).expect("signing key");
        TeamService::create_team_in_tx(
            &mut tx,
            &team_id,
            "t",
            None,
            &creator_pk,
            "creator",
            &creator_sk,
        )
        .await
        .expect("create team");
        tx.commit().await.unwrap();

        let svc = TeamService::with_key(pool.clone(), secret.clone());

        // Inject a token + a provisioned server, both born at the current gen (0).
        svc.mutate_as_admin(&team_id, |p, _| {
            p.integrations.push(integration("int-1", 0));
            p.servers.push(server("srv-1", true, 0));
            Ok(())
        })
        .await
        .expect("inject integration and server");

        // A second member to remove (can't remove self / the last admin).
        let member_secret = crypto::test_helpers::generate_secret_key();
        let member_pk = derive_public_key(&member_secret).expect("derive member key");
        svc.add_member(&team_id, &member_pk, "", "member", TeamRole::Member)
            .await
            .expect("add member");

        svc.remove_member(&team_id, &member_pk)
            .await
            .expect("remove member");
        let after = svc.get_team_payload(&team_id).await.unwrap().payload;
        let generation = after.rotation_generation;
        assert_eq!(generation, 1, "the removal advanced the generation");
        assert!(
            after.integrations[0].is_exposed(generation),
            "token exposed"
        );
        assert!(
            after.servers[0].is_exposed(generation),
            "provisioned server exposed"
        );

        // Acknowledge refuses while the server SSH rotation is still unsettled.
        assert!(
            svc.acknowledge_credential_rotation(&team_id).await.is_err(),
            "acknowledge must refuse while a server is still exposed"
        );

        // Simulate the SSH rotation completing for the server.
        svc.mutate_as_admin(&team_id, |p, _| {
            p.servers[0].rotated_generation = p.rotation_generation;
            Ok(())
        })
        .await
        .expect("settle server rotation");

        // Now acknowledge settles the token to the current generation.
        svc.acknowledge_credential_rotation(&team_id)
            .await
            .expect("acknowledge");
        let after_ack = svc.get_team_payload(&team_id).await.unwrap().payload;
        let generation = after_ack.rotation_generation;
        assert!(
            !after_ack.integrations[0].is_exposed(generation),
            "token settled by acknowledge"
        );
        assert!(
            !after_ack.servers[0].is_exposed(generation),
            "server settled"
        );

        pool.close().await;
    }

    /// D3 wiring: once the carried-forward history outgrows the threshold,
    /// `build_and_persist_blob` compacts the snapshot before signing. The stored
    /// blob becomes shallow yet still decrypts to the exact current view and
    /// generation, proving a compacted snapshot signs and round-trips losslessly
    /// through the envelope on the real service seam.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn oversized_history_is_compacted_on_persist() {
        let dir = tempfile::tempdir().expect("temp dir");
        let db_path = dir.path().join("fadogen-test.sqlite");
        let url = format!("sqlite:{}?mode=rwc", db_path.display());
        let pool = SqlitePoolOptions::new()
            .max_connections(5)
            .connect(&url)
            .await
            .expect("connect temp sqlite");
        sqlx::migrate!().run(&pool).await.expect("run migrations");

        let secret = crypto::test_helpers::generate_secret_key();
        let creator_pk = derive_public_key(&secret).expect("derive public key");
        let team_id = uuid::Uuid::new_v4().to_string();
        let mut tx = pool.begin().await.unwrap();
        let creator_sk = TeamService::signing_keypair_from_secret(&secret).expect("signing key");
        TeamService::create_team_in_tx(
            &mut tx,
            &team_id,
            "t",
            None,
            &creator_pk,
            "creator",
            &creator_sk,
        )
        .await
        .expect("create team");
        tx.commit().await.unwrap();

        let svc = TeamService::with_key(pool.clone(), secret.clone());

        // Grow a tall history cheaply (CRDT only, no per-step crypto), well past the
        // compaction threshold so the next persist must compact.
        let decrypted = svc.get_team_payload(&team_id).await.unwrap();
        let mut base = decrypted.snapshot.clone();
        for i in 0..540 {
            let mut p = crdt::hydrate(&base).unwrap();
            p.description = Some(format!("v{i}"));
            base = crdt::apply_onto(&base, &p).unwrap();
        }
        assert!(
            !crdt::is_shallow(&base).unwrap() && crdt::history_len(&base).unwrap() > 512,
            "the grown history is full and past the threshold"
        );

        // Persist through the real service seam (apply_onto + compact_if_oversized).
        let payload = crdt::hydrate(&base).unwrap();
        let material = TeamService::resolve_signing_material(&decrypted, false).unwrap();
        svc.build_and_persist_blob(
            &team_id,
            &payload,
            &base,
            &crate::domain::teams::envelope::BlobAuthority {
                signing_key: &material.signing_key,
                control_log: &decrypted.control_log,
                version: decrypted.version + 1,
            },
            crate::domain::teams::service::SizePolicy::Unrefusable,
        )
        .await
        .expect("persist oversized blob");

        // The stored blob is now shallow, yet decrypts to the exact current view.
        let after = svc.get_team_payload(&team_id).await.unwrap();
        assert!(
            crdt::is_shallow(&after.snapshot).unwrap(),
            "persisting an oversized history compacts the stored blob"
        );
        assert_eq!(after.payload.description.as_deref(), Some("v539"));
        assert_eq!(after.payload.name, "t");

        pool.close().await;
    }

    /// PARITY (the P2.1b gate): the control log produced by the REAL write path folds
    /// to exactly the data-plane member set, same public keys, roles, and pinned
    /// signing identities, so the P2 cutover can swap the authority source (key chain
    /// + payload → the fold) without changing the resolved membership. Exercises the
    /// whole producer surface: genesis, `AddMember`, `ChangeRole`, and an admin
    /// `RemoveMember` (which also emits a `RotateDataKey`).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn control_log_folds_to_the_data_plane_member_set() {
        use crate::domain::teams::control;

        let dir = tempfile::tempdir().expect("temp dir");
        let db_path = dir.path().join("fadogen-test.sqlite");
        let url = format!("sqlite:{}?mode=rwc", db_path.display());
        let pool = SqlitePoolOptions::new()
            .max_connections(5)
            .connect(&url)
            .await
            .expect("connect temp sqlite");
        sqlx::migrate!().run(&pool).await.expect("run migrations");

        let secret = crypto::test_helpers::generate_secret_key();
        let creator_pk = derive_public_key(&secret).expect("derive public key");
        let creator_sk = TeamService::signing_keypair_from_secret(&secret).expect("signing key");
        let team_id = uuid::Uuid::new_v4().to_string();
        let mut tx = pool.begin().await.unwrap();
        TeamService::create_team_in_tx(
            &mut tx,
            &team_id,
            "t",
            None,
            &creator_pk,
            "founder",
            &creator_sk,
        )
        .await
        .expect("create team");
        tx.commit().await.unwrap();

        let svc = TeamService::with_key(pool.clone(), secret.clone());

        // Two new members, each with a real (mnemonic-derived) signing identity.
        let identity_of = |s: &str| {
            crypto::verifying_key_to_base64(
                &TeamService::signing_keypair_from_secret(s)
                    .unwrap()
                    .verifying_key(),
            )
        };
        let b_secret = crypto::test_helpers::generate_secret_key();
        let b_pk = derive_public_key(&b_secret).unwrap();
        let c_secret = crypto::test_helpers::generate_secret_key();
        let c_pk = derive_public_key(&c_secret).unwrap();

        svc.add_member(
            &team_id,
            &b_pk,
            &identity_of(&b_secret),
            "b",
            TeamRole::Member,
        )
        .await
        .expect("add b");
        svc.add_member(
            &team_id,
            &c_pk,
            &identity_of(&c_secret),
            "c",
            TeamRole::Admin,
        )
        .await
        .expect("add c");
        svc.update_member_role(&team_id, &b_pk, TeamRole::Admin)
            .await
            .expect("promote b"); // ChangeRole
        svc.remove_member(&team_id, &c_pk).await.expect("remove c"); // RemoveMember + RotateDataKey

        let decrypted = svc.get_team_payload(&team_id).await.unwrap();
        let resolution = control::fold::resolve(&decrypted.control_log);

        // The whole produced log is authorized and causally complete.
        assert!(
            resolution.rejected.is_empty(),
            "no op should be rejected: {:?}",
            resolution.rejected
        );
        assert!(
            resolution.pending.is_empty(),
            "no op should be pending: {:?}",
            resolution.pending
        );

        // Parity on the authority projection: public key -> (role, signing identity).
        assert_eq!(
            resolution.state.member_count(),
            decrypted.payload.members.len(),
            "member counts must match"
        );
        for m in &decrypted.payload.members {
            let resolved = resolution
                .state
                .member(&m.public_key)
                .unwrap_or_else(|| panic!("member {} missing from the fold", m.public_key));
            assert_eq!(resolved.role, m.role, "role parity for {}", m.public_key);
            assert_eq!(
                resolved.signing_identity, m.signing_identity,
                "identity parity for {}",
                m.public_key
            );
        }
        // The admin removal rotated the data key in the control plane too.
        assert!(
            resolution.state.data_key().is_some(),
            "removing an admin must emit a RotateDataKey"
        );

        pool.close().await;
    }

    /// Sets up an on-disk team and returns (dir, pool, team_id, founder secret).
    async fn team_on_disk() -> (tempfile::TempDir, sqlx::SqlitePool, String, String) {
        let dir = tempfile::tempdir().expect("temp dir");
        let db_path = dir.path().join("fadogen-test.sqlite");
        let url = format!("sqlite:{}?mode=rwc", db_path.display());
        let pool = SqlitePoolOptions::new()
            .max_connections(5)
            .connect(&url)
            .await
            .expect("connect temp sqlite");
        sqlx::migrate!().run(&pool).await.expect("run migrations");

        let secret = crypto::test_helpers::generate_secret_key();
        let creator_pk = derive_public_key(&secret).expect("derive public key");
        let creator_sk = TeamService::signing_keypair_from_secret(&secret).expect("signing key");
        let team_id = uuid::Uuid::new_v4().to_string();
        let mut tx = pool.begin().await.unwrap();
        TeamService::create_team_in_tx(
            &mut tx,
            &team_id,
            "t",
            None,
            &creator_pk,
            "founder",
            &creator_sk,
        )
        .await
        .expect("create team");
        tx.commit().await.unwrap();
        (dir, pool, team_id, secret)
    }

    fn signing_identity_of(secret: &str) -> String {
        crypto::verifying_key_to_base64(
            &TeamService::signing_keypair_from_secret(secret)
                .unwrap()
                .verifying_key(),
        )
    }

    /// The control-plane TOFU anchor (`trusted_genesis_hash`) is pinned at team
    /// creation and equals the hash of the genesis op carried in the blob's control
    /// log, the immutable root a peer authenticates remote frames against.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn genesis_anchor_is_pinned_at_create() {
        use crate::domain::teams::control;
        use crate::domain::teams::repository::TeamRepository;

        let (_dir, pool, team_id, secret) = team_on_disk().await;

        let pinned = TeamRepository::new(pool.clone())
            .get_trusted_genesis_hash(&team_id)
            .await
            .unwrap()
            .expect("genesis anchor pinned at create");

        let svc = TeamService::with_key(pool.clone(), secret);
        let decrypted = svc.get_team_payload(&team_id).await.unwrap();
        let genesis = control::fold::genesis(&decrypted.control_log)
            .expect("blob carries a genesis op")
            .id()
            .to_hex();

        assert_eq!(
            pinned, genesis,
            "the pinned anchor matches the blob's genesis"
        );
        pool.close().await;
    }

    /// At creation the control log carries a `RotateDataKey` right after the genesis,
    /// so the fold's `data_key()` equals the team verifying key from the very first
    /// blob, making the control plane the single source of truth for the key that
    /// signs the payload (the P2.3 authority cutover).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn create_seeds_the_initial_data_key_into_the_control_log() {
        use crate::domain::teams::control;

        let (_dir, pool, team_id, secret) = team_on_disk().await;
        let svc = TeamService::with_key(pool.clone(), secret);
        let decrypted = svc.get_team_payload(&team_id).await.unwrap();

        let resolution = control::fold::resolve(&decrypted.control_log);
        assert_eq!(
            resolution.state.data_key(),
            Some(decrypted.team_verifying_key.as_str()),
            "the genesis is immediately followed by a RotateDataKey for the signing key"
        );
        pool.close().await;
    }

    /// `update_member` must enforce the last-admin guard its sibling mutations do:
    /// demoting the sole admin is rejected (no admin-less team, no control-log
    /// divergence), mirroring `update_member_role`/`remove_member`.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn update_member_guards_the_last_admin() {
        let (_dir, pool, team_id, secret) = team_on_disk().await;
        let founder_pk = derive_public_key(&secret).unwrap();
        let svc = TeamService::with_key(pool.clone(), secret.clone());

        // Demote the sole admin → rejected.
        let demote = svc
            .update_member(&team_id, &founder_pk, "founder", TeamRole::Member)
            .await;
        assert!(
            matches!(demote, Err(TeamError::LastAdmin(_))),
            "demoting the sole admin must be rejected, got {demote:?}"
        );

        // The team is untouched: the founder is still the sole admin.
        let payload = svc.get_team_payload(&team_id).await.unwrap().payload;
        assert_eq!(payload.members.len(), 1);
        assert_eq!(payload.members[0].public_key, founder_pk);
        assert_eq!(payload.members[0].role, TeamRole::Admin);

        pool.close().await;
    }

    /// Editing a NON-last admin's name and demoting them via `update_member` updates
    /// the payload, keeps the control log in parity with it, and the demotion rotates
    /// the data key.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn update_member_edits_name_and_demotes_preserving_parity() {
        use crate::domain::teams::{control, envelope};

        let (_dir, pool, team_id, secret) = team_on_disk().await;
        let svc = TeamService::with_key(pool.clone(), secret.clone());

        // A second admin B, so the founder is never the last admin in what follows.
        let b_secret = crypto::test_helpers::generate_secret_key();
        let b_pk = derive_public_key(&b_secret).unwrap();
        svc.add_member(
            &team_id,
            &b_pk,
            &signing_identity_of(&b_secret),
            "b",
            TeamRole::Admin,
        )
        .await
        .expect("add b");

        let assert_parity = |decrypted: &envelope::DecryptedTeam| {
            let r = control::fold::resolve(&decrypted.control_log);
            assert!(r.rejected.is_empty(), "rejected: {:?}", r.rejected);
            assert!(r.pending.is_empty(), "pending: {:?}", r.pending);
            assert_eq!(r.state.member_count(), decrypted.payload.members.len());
            for m in &decrypted.payload.members {
                let resolved = r
                    .state
                    .member(&m.public_key)
                    .unwrap_or_else(|| panic!("member {} missing from fold", m.public_key));
                assert_eq!(resolved.role, m.role, "role parity for {}", m.public_key);
            }
        };

        // Rename B while keeping the admin role: name updates, membership unchanged.
        let before_rename = svc.get_team_payload(&team_id).await.unwrap();
        svc.update_member(&team_id, &b_pk, "b-renamed", TeamRole::Admin)
            .await
            .expect("rename b");
        let after_rename = svc.get_team_payload(&team_id).await.unwrap();
        assert_eq!(
            after_rename
                .payload
                .members
                .iter()
                .find(|m| m.public_key == b_pk)
                .unwrap()
                .name,
            "b-renamed"
        );
        assert_eq!(
            after_rename.team_verifying_key, before_rename.team_verifying_key,
            "a rename with no role change must not rotate the data key"
        );
        assert_parity(&after_rename);

        // Demote B to member: rotates the data key (a fresh `RotateDataKey` op the
        // fold now establishes as the current data key), with parity preserved.
        let data_key_before = after_rename.team_verifying_key.clone();
        svc.update_member(&team_id, &b_pk, "b-renamed", TeamRole::Member)
            .await
            .expect("demote b");
        let after_demote = svc.get_team_payload(&team_id).await.unwrap();
        assert_ne!(
            after_demote.team_verifying_key, data_key_before,
            "demoting an admin must rotate the team data key"
        );
        assert_eq!(
            after_demote
                .payload
                .members
                .iter()
                .find(|m| m.public_key == b_pk)
                .unwrap()
                .role,
            TeamRole::Member
        );
        assert_parity(&after_demote);

        pool.close().await;
    }

    /// SOFT-EVICTION lifecycle (#1): marking a team evicted hides it from the listing
    /// and the current-team resolution WITHOUT deleting the row, keeps its recovery
    /// timestamp monotone (a re-sent forged eviction can't push the purge deadline),
    /// `clear_evicted` reinstates it, and `evicted_before` selects only teams past a
    /// given cutoff, the purge sweep's input.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn soft_eviction_hides_recovers_and_purges_by_grace() {
        use crate::domain::teams::repository::TeamRepository;

        let dir = tempfile::tempdir().expect("temp dir");
        let db_path = dir.path().join("fadogen-evict.sqlite");
        let url = format!("sqlite:{}?mode=rwc", db_path.display());
        let pool = SqlitePoolOptions::new()
            .max_connections(5)
            .connect(&url)
            .await
            .expect("connect temp sqlite");
        sqlx::migrate!().run(&pool).await.expect("run migrations");

        let secret = crypto::test_helpers::generate_secret_key();
        let creator_pk = derive_public_key(&secret).expect("derive public key");
        let team_id = uuid::Uuid::new_v4().to_string();
        let mut tx = pool.begin().await.unwrap();
        let creator_sk = TeamService::signing_keypair_from_secret(&secret).expect("signing key");
        TeamService::create_team_in_tx(
            &mut tx,
            &team_id,
            "t",
            None,
            &creator_pk,
            "creator",
            &creator_sk,
        )
        .await
        .expect("create team");
        tx.commit().await.unwrap();

        let svc = TeamService::with_key(pool.clone(), secret.clone());
        let repo = TeamRepository::new(pool.clone());

        // Active: the team is listed and is the resolvable current team.
        assert_eq!(svc.list_teams().await.unwrap().len(), 1);
        assert!(!repo.is_evicted(&team_id).await.unwrap());
        assert!(svc.resolve_current_team().await.unwrap().is_some());

        // Soft-evict: hidden from the listing, current-team resolution drops it, but the
        // row (and its still-decryptable blob) is retained.
        repo.mark_evicted(&team_id, "2026-01-01T00:00:00+00:00")
            .await
            .unwrap();
        assert!(repo.is_evicted(&team_id).await.unwrap());
        assert!(
            svc.list_teams().await.unwrap().is_empty(),
            "a soft-evicted team is hidden from the listing"
        );
        assert!(
            svc.resolve_current_team().await.unwrap().is_none(),
            "the evicted team is no longer the current team"
        );
        assert!(
            repo.get_by_id(&team_id).await.is_ok(),
            "the row is retained"
        );

        // Monotone: a second (later) eviction does NOT overwrite the original timestamp.
        repo.mark_evicted(&team_id, "2026-06-01T00:00:00+00:00")
            .await
            .unwrap();
        assert_eq!(
            repo.get_by_id(&team_id)
                .await
                .unwrap()
                .evicted_at
                .as_deref(),
            Some("2026-01-01T00:00:00+00:00"),
            "the eviction timestamp stays at its first value"
        );

        // Purge selection: past the grace cutoff it is listed; before it, it is not.
        assert_eq!(
            repo.evicted_before("2026-02-01T00:00:00+00:00")
                .await
                .unwrap(),
            vec![team_id.clone()],
            "an eviction older than the cutoff is purge-eligible"
        );
        assert!(
            repo.evicted_before("2025-12-01T00:00:00+00:00")
                .await
                .unwrap()
                .is_empty(),
            "an eviction newer than the cutoff is still in grace"
        );

        // Recovery: clearing the marker reinstates the team.
        repo.clear_evicted(&team_id).await.unwrap();
        assert!(!repo.is_evicted(&team_id).await.unwrap());
        assert_eq!(
            svc.list_teams().await.unwrap().len(),
            1,
            "clearing the eviction restores the team to the listing"
        );

        pool.close().await;
    }
}

#[cfg(test)]
mod lost_update_tests {
    use super::TeamService;
    use crate::domain::identity::service::derive_public_key;
    use crate::domain::teams::{blob_lock, crypto};
    use sqlx::sqlite::SqlitePoolOptions;
    use std::time::Duration;

    /// Two admins of the same team mutate different fields concurrently. Without
    /// per-team serialization of the read-modify-write, both read version N, both
    /// mint N+1, and the second write silently reverts the first (lost update),
    /// even though both commands return `Ok`.
    ///
    /// The `blob_lock` test seam parks task A right after its read so the
    /// interleaving is deterministic, the final-state assertion, not timing,
    /// decides pass/fail. RED before the per-team lock, GREEN after.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_mutate_as_admin_does_not_lose_an_update() {
        // Temp FILE db (not `:memory:`, whose per-connection isolation would
        // defeat a multi-connection pool), migrated from scratch like production.
        let dir = tempfile::tempdir().expect("temp dir");
        let db_path = dir.path().join("fadogen-test.sqlite");
        let url = format!("sqlite:{}?mode=rwc", db_path.display());
        let pool = SqlitePoolOptions::new()
            .max_connections(5)
            .connect(&url)
            .await
            .expect("connect temp sqlite");
        sqlx::migrate!().run(&pool).await.expect("run migrations");

        // A team whose creator (our identity) is the sole admin.
        let secret = crypto::test_helpers::generate_secret_key();
        let creator_pk = derive_public_key(&secret).expect("derive public key");
        let team_id = uuid::Uuid::new_v4().to_string();
        let mut tx = pool.begin().await.unwrap();
        let creator_sk = TeamService::signing_keypair_from_secret(&secret).expect("signing key");
        TeamService::create_team_in_tx(
            &mut tx,
            &team_id,
            "orig",
            None,
            &creator_pk,
            "creator",
            &creator_sk,
        )
        .await
        .expect("create team");
        tx.commit().await.unwrap();

        // Arm the after-read pause: the FIRST mutator to read parks until resumed.
        let (reached, resume) = blob_lock::test_pause_arm(&team_id);

        // Task A sets the description; its rebuild base is version 1.
        let svc_a = TeamService::with_key(pool.clone(), secret.clone());
        let id_a = team_id.clone();
        let a = tokio::spawn(async move {
            svc_a
                .mutate_as_admin(&id_a, |p, _| {
                    p.description = Some("from_A".to_string());
                    Ok(())
                })
                .await
        });

        // A has decrypted v1 and is parked (holding the lock once the fix is in).
        reached.notified().await;

        // Task B renames. Pre-fix it runs to completion now (writes v2); post-fix
        // it blocks at lock-acquire behind A.
        let svc_b = TeamService::with_key(pool.clone(), secret.clone());
        let id_b = team_id.clone();
        let mut b = tokio::spawn(async move {
            svc_b
                .mutate_as_admin(&id_b, |p, _| {
                    p.name = "from_B".to_string();
                    Ok(())
                })
                .await
        });

        // Liveness valve, NOT a correctness gate: pre-fix B finishes in
        // microseconds; post-fix B is blocked on the lock so this elapses.
        let b_blocked = tokio::time::timeout(Duration::from_millis(500), &mut b)
            .await
            .is_err();

        resume.notify_one();
        a.await.unwrap().expect("A mutation succeeds");
        if b_blocked {
            b.await.unwrap().expect("B mutation succeeds");
        }

        let svc = TeamService::with_key(pool.clone(), secret);
        let payload = svc.get_team_payload(&team_id).await.unwrap().payload;

        assert_eq!(
            payload.description.as_deref(),
            Some("from_A"),
            "A's description was lost to a concurrent write"
        );
        assert_eq!(
            payload.name, "from_B",
            "B's rename was lost to a concurrent write (lost update)"
        );

        pool.close().await;
    }
}

#[cfg(test)]
mod removal_tests {
    use super::TeamService;
    use crate::domain::servers::deployment::shared_tests;
    use crate::domain::teams::crypto;
    use crate::domain::teams::model::TeamRole;
    use crate::domain::teams::repository::TeamRepository;

    /// Deleting a team would drop the tombstones this device owes its removed members and
    /// leave the topic that announces them, so the team stays until their retention ends.
    #[tokio::test]
    async fn a_team_is_not_deleted_while_this_device_owes_a_tombstone() {
        let (pool, secret, team, _) = shared_tests::setup().await;
        let teams = TeamService::with_key(pool.clone(), secret);
        let member_secret = crypto::test_helpers::generate_secret_key();
        let member_key = crypto::test_helpers::get_public_key(&member_secret);
        let member_identity = crypto::verifying_key_to_base64(
            &TeamService::signing_keypair_from_secret(&member_secret)
                .unwrap()
                .verifying_key(),
        );
        teams
            .add_member(
                &team,
                &member_key,
                &member_identity,
                "Member",
                TeamRole::Member,
            )
            .await
            .unwrap();
        teams.remove_member(&team, &member_key).await.unwrap();
        let repository = TeamRepository::new(pool.clone());
        assert!(teams.delete_team(&team).await.is_err());
        assert!(repository.get_by_id(&team).await.is_ok());
        // Once the retention ends, nothing is owed any more.
        sqlx::query("UPDATE team_tombstones SET expires_at = ?")
            .bind((chrono::Utc::now() - chrono::Duration::seconds(1)).to_rfc3339())
            .execute(&pool)
            .await
            .unwrap();
        teams.delete_team(&team).await.unwrap();
        assert!(repository.get_by_id(&team).await.is_err());
    }

    /// A removal writes its blob and its tombstone together. When the tombstone cannot be
    /// recorded, the removal fails and leaves the stored blob as it was, so that no removal
    /// persists without the tombstone that lets the removed member authenticate it.
    #[tokio::test]
    async fn a_removal_whose_tombstone_cannot_be_recorded_leaves_the_team_unchanged() {
        let (pool, secret, team, _) = shared_tests::setup().await;
        let teams = TeamService::with_key(pool.clone(), secret);
        let member_secret = crypto::test_helpers::generate_secret_key();
        let member_key = crypto::test_helpers::get_public_key(&member_secret);
        let member_identity = crypto::verifying_key_to_base64(
            &TeamService::signing_keypair_from_secret(&member_secret)
                .unwrap()
                .verifying_key(),
        );
        teams
            .add_member(
                &team,
                &member_key,
                &member_identity,
                "Member",
                TeamRole::Member,
            )
            .await
            .unwrap();
        let repository = TeamRepository::new(pool.clone());
        let before = repository.get_blob(&team).await.unwrap();
        sqlx::query(
            "CREATE TRIGGER refuse_tombstones BEFORE INSERT ON team_tombstones BEGIN SELECT RAISE(FAIL, 'tombstone refused'); END",
        )
        .execute(&pool)
        .await
        .unwrap();

        assert!(teams.remove_member(&team, &member_key).await.is_err());
        assert_eq!(repository.get_blob(&team).await.unwrap(), before);
    }
}
