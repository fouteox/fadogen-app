use super::*;

impl ServerService {
    /// Materializes a server's desired Cloudflare tunnel via the API (create
    /// tunnel + ingress + connector token + proxied DNS) and persists the
    /// ids/token. Idempotent: a no-op once a tunnel id is stored (so a retried
    /// provisioning run reuses the existing tunnel). Returns a blob update to
    /// broadcast when it materialized something.
    pub async fn materialize_tunnel_if_needed(
        &self,
        team_id: &str,
        server_id: &str,
    ) -> Result<Option<BlobUpdate>> {
        let decrypted = self
            .team_service
            .get_team_payload(team_id)
            .await
            .map_err(ServerError::from)?;
        let server = tunnel_server(&decrypted.payload, server_id)?;
        let Some(tunnel) = server.tunnel.as_ref() else {
            return Ok(None);
        };
        if tunnel.tunnel_id.is_some() {
            return Ok(None);
        }

        let creds = Self::cloudflare_creds(&decrypted.payload, &tunnel.integration_id)?;
        let setup = cloudflare::setup_tunnel_for_server(
            &creds,
            &server.name,
            &tunnel.zone_id,
            &tunnel.zone_name,
            &tunnel.ssh_subdomain,
            server.sshd_port,
        )
        .await?;

        self.update_server(team_id, server_id, move |server| {
            if let Some(t) = server.tunnel.as_mut() {
                t.tunnel_id = Some(setup.tunnel_id);
                t.tunnel_token = Some(setup.tunnel_token);
                t.dns_record_id = Some(setup.dns_record_id);
            }
        })
        .await
        .map(Some)
    }

    /// Resolves the Cloudflare credentials that own a server's tunnel (via the
    /// tunnel's `integration_id`), the token a tunnel rotation needs. Errors if
    /// the server has no tunnel or the credentials can't be parsed, so a missing
    /// or invalid Cloudflare token fails the rotation cleanly (retry once the token
    /// is re-pasted) instead of panicking.
    pub async fn cloudflare_creds_for_tunnel(
        &self,
        team_id: &str,
        server_id: &str,
    ) -> Result<IntegrationCredentials> {
        let decrypted = self
            .team_service
            .get_team_payload(team_id)
            .await
            .map_err(ServerError::from)?;
        let server = tunnel_server(&decrypted.payload, server_id)?;
        let tunnel = server
            .tunnel
            .as_ref()
            .ok_or_else(|| ServerError::Validation("server has no tunnel".to_string()))?;
        Self::cloudflare_creds(&decrypted.payload, &tunnel.integration_id)
    }

    /// The hostnames a server's tunnel routes to its tunneled sites, which a
    /// tunnel rotation carries over to the replacement tunnel.
    pub async fn tunneled_site_hostnames(
        &self,
        team_id: &str,
        server_id: &str,
    ) -> Result<Vec<String>> {
        let decrypted = self
            .team_service
            .get_team_payload(team_id)
            .await
            .map_err(ServerError::from)?;
        Ok(
            crate::domain::servers::deployment::shared::tunneled_hostnames(
                &decrypted.payload,
                server_id,
            ),
        )
    }

    /// Persists a freshly created replacement tunnel into the blob, the **crash
    /// anchor** of a tunnel-token rotation: the current (old) `tunnel_id`/
    /// `tunnel_token` are captured into `previous_*`, the new ones take their place,
    /// `dns_record_id` is kept (the same record is repointed in place), and the
    /// generation is **not** advanced (the cutover isn't done). A resuming admin
    /// sees `previous_tunnel_id.is_some()` and finishes the cutover deterministically
    /// instead of minting a third tunnel. Returns the blob update to broadcast.
    pub async fn persist_rotated_tunnel(
        &self,
        team_id: &str,
        server_id: &str,
        new_tunnel_id: String,
        new_tunnel_token: String,
    ) -> Result<BlobUpdate> {
        self.update_server(team_id, server_id, move |server| {
            if let Some(tunnel) = server.tunnel.as_mut() {
                tunnel.previous_tunnel_id = tunnel.tunnel_id.take();
                tunnel.previous_tunnel_token = tunnel.tunnel_token.take();
                tunnel.tunnel_id = Some(new_tunnel_id);
                tunnel.tunnel_token = Some(new_tunnel_token);
            }
            server.rotation_in_progress = true;
            server.rotation_error = None;
        })
        .await
    }

    /// Tears down a server's materialized tunnel (the CF tunnel **and** its DNS
    /// record), clears the materialized ids/token from the blob, and **settles the
    /// server** to the current generation, all of the blob mutation atomically
    /// under one lock. The desired tunnel config is kept so the next provisioning
    /// re-materializes a fresh tunnel born at the current generation. Used to rotate
    /// the exposed token of an **unprovisioned** tunneled server (no host to
    /// redeploy a connector on).
    ///
    /// Settling to the generation read *inside the lock* (rather than one captured
    /// before the slow CF teardown) is what makes a concurrent member removal during
    /// the teardown safe: the token is already dead, and once the tunnel is cleared
    /// the server is a plain unprovisioned, tunnel-less one that the in-blob
    /// regeneration path settles on any future removal. The CF teardown error is
    /// propagated so a failure leaves the token live and the rotation retryable.
    pub async fn dematerialize_tunnel(&self, team_id: &str, server_id: &str) -> Result<BlobUpdate> {
        self.remove_remote_tunnel(team_id, server_id).await?;
        self.mutate_server(team_id, server_id, |server, generation| {
            clear_tunnel(server);
            // Settle to the generation observed under this lock; the token is
            // dead, so any concurrent removal is covered (monotonic guard).
            server.rotated_generation = server.rotated_generation.max(generation);
            server.rotation_in_progress = false;
            server.rotation_error = None;
        })
        .await
        .map(|(_, update)| update)
    }

    /// Tears down a server's materialized tunnel at Cloudflare (the tunnel **and**
    /// its DNS record) and clears the materialized ids/token in the blob, but does
    /// **not** settle the generation, unlike [`Self::dematerialize_tunnel`]. Used by
    /// the bootstrap-rotation path for a half-provisioned **cloud** server that
    /// also materialized a tunnel: the bootstrap key and the tunnel token are torn
    /// down together and settled once, by the caller, at the rotation's target
    /// generation (so a removal advancing the generation mid-rotation re-runs the
    /// whole thing, never marking the server settled while a just-removed member
    /// still holds the freshly deployed root key). The CF teardown error is
    /// propagated so a failure leaves the token live and the rotation retryable.
    pub async fn teardown_materialized_tunnel(
        &self,
        team_id: &str,
        server_id: &str,
    ) -> Result<BlobUpdate> {
        self.remove_remote_tunnel(team_id, server_id).await?;
        self.update_server(team_id, server_id, |server| {
            clear_tunnel(server);
            server.rotation_in_progress = true;
            server.rotation_error = None;
        })
        .await
    }

    async fn remove_remote_tunnel(&self, team_id: &str, server_id: &str) -> Result<()> {
        let decrypted = self
            .team_service
            .get_team_payload(team_id)
            .await
            .map_err(ServerError::from)?;
        let server = tunnel_server(&decrypted.payload, server_id)?;
        let tunnel = server
            .tunnel
            .as_ref()
            .ok_or_else(|| ServerError::Validation("server has no tunnel".to_string()))?;

        if tunnel.tunnel_id.is_some() {
            let creds = Self::cloudflare_creds(&decrypted.payload, &tunnel.integration_id)?;
            cloudflare::teardown_tunnel(&creds, tunnel)
                .await
                .map_err(ServerError::from)?;
        }

        Ok(())
    }
}

fn tunnel_server<'a>(payload: &'a TeamPayload, server_id: &str) -> Result<&'a Server> {
    payload
        .servers
        .iter()
        .find(|s| s.id == server_id)
        .ok_or_else(|| ServerError::InvalidInput(format!("Server {server_id} not found")))
}
fn clear_tunnel(server: &mut Server) {
    if let Some(t) = server.tunnel.as_mut() {
        t.tunnel_id = None;
        t.tunnel_token = None;
        t.dns_record_id = None;
        t.previous_tunnel_id = None;
        t.previous_tunnel_token = None;
    }
}
