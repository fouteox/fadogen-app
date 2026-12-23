use super::*;
use crate::domain::servers::providers::ServerCreator;
use crate::infra::ssh::generate_ed25519_keypair;

impl ServerService {
    /// Ids of servers still exposed at the current generation that a background
    /// rotation task must (re)run for: every server whose host may hold the app's
    /// keys, provisioned or cut on the way (SSH keys +,
    /// if tunneled, the connector token rotate over the network), an
    /// **unprovisioned server whose tunnel is materialized** (its live connector
    /// token must be torn down), and an **unprovisioned cloud server whose
    /// bootstrap key is still exposed** (its root key must be rotated against the
    /// host, only once it has an IP to reach). An unprovisioned server with
    /// nothing deployed on a host/edge (a manual server, or a cloud one already
    /// hardened) is rotated in-blob at removal/merge and never appears here, and a
    /// server mid-provisioning is skipped so the task never races the run.
    pub async fn servers_needing_rotation(&self, team_id: &str) -> Result<Vec<String>> {
        let decrypted = self
            .team_service
            .get_team_payload(team_id)
            .await
            .map_err(ServerError::from)?;
        let generation = decrypted.payload.rotation_generation;
        Ok(decrypted
            .payload
            .servers
            .into_iter()
            .filter(|s| {
                s.is_exposed(generation)
                    && s.status != ServerStatus::Provisioning
                    && (s.has_deployed_keys()
                        || s.has_materialized_tunnel()
                        || (s.has_exposed_bootstrap() && !s.ip.is_empty()))
            })
            .map(|s| s.id)
            .collect())
    }

    /// Returns the team's current rotation generation (the value a starting SSH
    /// rotation targets), so the caller can later tell whether a removal advanced
    /// it mid-rotation.
    pub async fn rotation_generation(&self, team_id: &str) -> Result<u64> {
        let decrypted = self
            .team_service
            .get_team_payload(team_id)
            .await
            .map_err(ServerError::from)?;
        Ok(decrypted.payload.rotation_generation)
    }

    /// Flags that a device is now running this server's SSH-key rotation
    /// (surfaced as `InProgress`), clearing any prior failure. Returns the blob
    /// update to broadcast.
    pub async fn mark_rotation_in_progress(
        &self,
        team_id: &str,
        server_id: &str,
    ) -> Result<BlobUpdate> {
        self.update_server(team_id, server_id, |server| {
            server.rotation_in_progress = true;
            server.rotation_error = None;
        })
        .await
    }

    /// Records a failed rotation (retryable): keeps the server exposed (its
    /// generation is not advanced) and stores the error for the guide. Returns the
    /// blob update to broadcast.
    pub async fn fail_rotation(
        &self,
        team_id: &str,
        server_id: &str,
        error: String,
    ) -> Result<BlobUpdate> {
        self.update_server(team_id, server_id, |server| {
            server.rotation_in_progress = false;
            server.rotation_error = Some(error);
        })
        .await
    }

    /// Persists freshly deployed-and-verified SSH keypairs into the blob while the
    /// rotation is still in progress (the old keys are purged from the server
    /// next). Persisting the new keys *before* the purge is what keeps a crash
    /// safe: the server only ever drops the old key once the blob already holds a
    /// working new one, so management is never locked out. It also **anchors** the
    /// old public keys it must still purge (`old_managed_public`/`old_admin_public`),
    /// so an interrupted purge is recovered, and never orphans a removed member's
    /// old keys, on a retry, which must not re-derive "old" from the now-rotated
    /// keys. The generation is not advanced yet. Returns the blob update.
    pub async fn persist_rotated_keys(
        &self,
        team_id: &str,
        server_id: &str,
        old_managed_public: String,
        old_admin_public: String,
        keys: RotatedKeys,
    ) -> Result<BlobUpdate> {
        self.update_server(team_id, server_id, |server| {
            server.previous_managed_public = Some(old_managed_public);
            server.previous_admin_public = Some(old_admin_public);
            server.managed_private_key = Some(keys.managed_private_key);
            server.managed_public_key = Some(keys.managed_public_key);
            server.admin_private_key = Some(keys.admin_private_key);
            server.admin_public_key = Some(keys.admin_public_key);
            server.rotation_in_progress = true;
            server.rotation_error = None;
        })
        .await
    }

    /// Persists a freshly deployed-and-verified **bootstrap** (root) keypair's
    /// private half into an unprovisioned cloud server's `initial_private_key`
    /// while the rotation is still in progress (the old root key is purged from the
    /// host next). Like [`Self::persist_rotated_keys`], persisting *before* the
    /// purge is what keeps a crash safe: the blob only ever drops the old root key
    /// once it already holds a working new one, so `provision()` (which reads
    /// `initial_private_key`) and the purge step always have a connectable key,
    /// never a lockout. The generation is not advanced yet. Returns the blob update.
    pub async fn persist_rotated_bootstrap(
        &self,
        team_id: &str,
        server_id: &str,
        old_public_key: String,
        new_private_key: String,
    ) -> Result<BlobUpdate> {
        self.update_server(team_id, server_id, |server| {
            // Anchor the public half of the key this run must still purge BEFORE
            // overwriting the private key, otherwise the original key would be
            // unrecoverable on a retry and an interrupted purge would orphan a
            // removed member's root key on the host forever. Cleared on settle.
            server.previous_initial_public = Some(old_public_key);
            server.initial_private_key = Some(new_private_key);
            server.rotation_in_progress = true;
            server.rotation_error = None;
        })
        .await
    }

    /// Records that the managed and admin keys left a host the initial credentials
    /// still open: fresh keypairs, which no host holds, take their place, and the
    /// next provisioning deploys them. Settles the server when nothing else of it is
    /// live, to the generation read under the same lock: no removed member saw the
    /// fresh keys.
    pub async fn replace_retired_keys(&self, team_id: &str, server_id: &str) -> Result<BlobUpdate> {
        let managed = generate_ed25519_keypair()?;
        let admin = generate_ed25519_keypair()?;
        self.mutate_server(team_id, server_id, move |server, generation| {
            server.managed_private_key = Some(managed.private_openssh);
            server.managed_public_key = Some(managed.public_openssh);
            server.admin_private_key = Some(admin.private_openssh);
            server.admin_public_key = Some(admin.public_openssh);
            server.host_access = HostAccess::Initial;
            if !server.has_materialized_tunnel() && !server.has_exposed_bootstrap() {
                server.rotated_generation = server.rotated_generation.max(generation);
                server.rotation_in_progress = false;
                server.rotation_error = None;
            }
        })
        .await
        .map(|(_, update)| update)
    }

    /// Drops the bootstrap key of a server that `admin` opens, once the host no
    /// longer authorizes it.
    pub async fn forget_bootstrap_key(&self, team_id: &str, server_id: &str) -> Result<BlobUpdate> {
        self.update_server(team_id, server_id, |server| {
            server.initial_private_key = None;
            server.previous_initial_public = None;
        })
        .await
    }

    /// Best-effort provider-side cleanup after a bootstrap-key rotation: registers
    /// the new bootstrap public key at the cloud provider, swaps the server's
    /// `provider_ssh_key_id` to it, then deletes the old registered key. A no-op
    /// (returns `None`) for a server with no registered key, a manual server, or
    /// Linode, which inlines the raw key at creation rather than registering it.
    /// Failures are non-fatal and surface as `Err` for the caller to log: the
    /// host-side rotation already revoked the old root key, which is the actual
    /// revocation; the registered key is a public value kept only for teardown
    /// hygiene. Returns the blob update when `provider_ssh_key_id` changed.
    pub async fn rotate_provider_bootstrap_key(
        &self,
        team_id: &str,
        server_id: &str,
        new_public_key: &str,
    ) -> Result<Option<BlobUpdate>> {
        let server = self.get_server(team_id, server_id).await?;
        let (Some(integration_id), Some(old_key_id)) = (
            server.integration_id.clone(),
            server.provider_ssh_key_id.clone(),
        ) else {
            return Ok(None);
        };

        let (provider, token, _) = self.resolve_provider(team_id, &integration_id).await?;
        let key_name = format!("fadogen-{}", uuid::Uuid::new_v4().simple());
        let key_ref = provider
            .register_ssh_key(&token, &key_name, new_public_key)
            .await?;
        let Some(new_key_id) = key_ref.registered_id else {
            return Ok(None);
        };

        let nid = new_key_id.clone();
        let blob_update = self
            .update_server(team_id, server_id, move |server| {
                server.provider_ssh_key_id = Some(nid);
            })
            .await?;

        // The new key is now tracked in the blob, so the old one can be removed.
        if let Err(e) = provider.delete_ssh_key(&token, &old_key_id).await {
            log::warn!("[Rotation] Failed to delete old provider SSH key {old_key_id}: {e}");
        }
        Ok(Some(blob_update))
    }

    /// Completes a rotation by advancing the server to `target_generation` (the
    /// generation observed when the rotation started) and clearing the in-progress
    /// / error hints. Returns `(needs_rerun, blob_update)`: `needs_rerun` is true
    /// when a member removal advanced the team generation *during* the rotation, so
    /// the just-deployed keys are already exposed to the newly removed member and a
    /// fresh rotation must run, the generation comparison replaces an explicit
    /// compare-and-set.
    pub async fn complete_rotation(
        &self,
        team_id: &str,
        server_id: &str,
        target_generation: u64,
    ) -> Result<(bool, BlobUpdate)> {
        self.mutate_server(team_id, server_id, move |server, generation| {
            // Advance monotonically: a concurrent removal + in-blob regeneration
            // may already have settled this server to a *higher* generation, and
            // writing the (now stale) target back would regress it from settled
            // to exposed.
            server.rotated_generation = server.rotated_generation.max(target_generation);
            server.rotation_in_progress = false;
            server.rotation_error = None;
            // The cutover is done; drop the crash anchors of the replaced
            // tunnel (harmless for a non-tunneled server) and of the rotated
            // bootstrap key (harmless for a non-cloud / provisioned server).
            if let Some(tunnel) = server.tunnel.as_mut() {
                tunnel.previous_tunnel_id = None;
                tunnel.previous_tunnel_token = None;
            }
            server.previous_initial_public = None;
            server.previous_managed_public = None;
            server.previous_admin_public = None;
            generation > target_generation
        })
        .await
    }
}
