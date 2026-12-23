use super::*;

impl TeamService {
    /// Records a member removal in the credential-rotation state.
    ///
    /// Every removed member (admin **or** plain member, the outer blob envelope
    /// decrypts for all members) has already read every secret in the blob, and
    /// the signing-key rotation only revokes future *blob* access. So each removal
    /// advances the team's
    /// [rotation generation](envelope::TeamPayload::rotation_generation): every
    /// credential whose own `rotated_generation` is now behind it becomes
    /// **exposed** (derived at the IPC boundary), demanding re-rotation,
    /// servers over SSH, integration tokens manually. Servers whose minted keypairs
    /// never reached a host are regenerated in place here (no SSH).
    ///
    /// A credential added concurrently by an offline admin, absent from this
    /// view, needs no special handling here: once the blobs merge it is simply
    /// behind the (now higher) generation and therefore exposed, and if it is an
    /// unprovisioned server [`Self::regenerate_exposed_unprovisioned_servers`]
    /// (run on every merge) regenerates it.
    pub(super) fn record_member_removal(payload: &mut envelope::TeamPayload) -> Result<()> {
        payload.rotation_generation += 1;
        Self::regenerate_exposed_unprovisioned_servers(payload)
    }

    /// Regenerates the in-blob keypairs of every exposed server whose host never
    /// received them, and advances it to the current generation. Idempotent and safe
    /// to run on every concurrent merge: a server whose host may hold the keys,
    /// provisioned or cut on the way, is left for the background task, which alone
    /// can remove them, and a server currently being provisioned is skipped so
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
                && !server.has_deployed_keys()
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
    fn regenerate_unprovisioned_server_keys(
        server: &mut crate::domain::teams::model::Server,
    ) -> Result<()> {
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
}
