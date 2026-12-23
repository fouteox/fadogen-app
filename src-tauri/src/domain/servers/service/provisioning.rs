use super::*;

impl ServerService {
    /// Records a successful provisioning: marks the managed user (so future
    /// operations connect via the already-stored managed key as `deploy`) and
    /// clears the now-dead first-connection secrets, hardening disables password
    /// auth and root SSH, so neither the password, the cloud bootstrap key, nor
    /// the sudo password can reach the server anymore (the privileged `admin`
    /// identity is key-only, passwordless sudo). Clearing `sudo_password` here is
    /// also what keeps a later member removal from re-exposing it: a provisioned
    /// server no longer carries it (Phase D). The managed keypair (generated at
    /// creation) is untouched. Returns the blob update to broadcast.
    pub async fn mark_provisioned(
        &self,
        team_id: &str,
        server_id: &str,
        managed_username: String,
    ) -> Result<BlobUpdate> {
        self.update_server(team_id, server_id, move |server| {
            server.managed_username = Some(managed_username);
            server.status = ServerStatus::Ready;
            // Drop all now-dead first-connection secrets: hardening disables
            // password auth and root SSH (`PermitRootLogin no`), so the cloud
            // bootstrap key can no longer reach anything. Future deployment
            // ops use the managed key as `deploy`; privileged break-glass is
            // the provider/host console. `sudo_password` is dropped too: the
            // privileged `admin` user is key-only with passwordless sudo, so
            // the app never needs it again, and dropping it keeps a later
            // removal from re-exposing it (Phase D).
            server.password = None;
            server.sudo_password = None;
            server.initial_private_key = None;
            server.initial_agent_public_key = None;
        })
        .await
    }

    /// Resolves a pending cloud server's public IP from its provider.
    ///
    /// Returns the (possibly updated) server and, when the IP was newly assigned,
    /// a blob update to broadcast. A no-op for servers that already have an IP,
    /// aren't waiting, or aren't provider-backed.
    pub async fn resolve_server_ip(
        &self,
        team_id: &str,
        server_id: &str,
    ) -> Result<(Server, Option<BlobUpdate>)> {
        let server = self.get_server(team_id, server_id).await?;

        let waiting = server.status == ServerStatus::WaitingForIp && server.ip.is_empty();
        let (Some(iid), Some(pid)) = (
            server.integration_id.clone(),
            server.provider_server_id.clone(),
        ) else {
            return Ok((server.strip_sensitive(), None));
        };
        if !waiting {
            return Ok((server.strip_sensitive(), None));
        }

        let (provider, token, _) = self.resolve_provider(team_id, &iid).await?;
        let Some(ip) = provider.get_server_ip(&token, &pid).await? else {
            return Ok((server.strip_sensitive(), None));
        };

        let (updated, blob_update) = self
            .mutate_server(team_id, server_id, move |server, _| {
                server.ip = ip;
                server.status = ServerStatus::Created;
                server.clone().strip_sensitive()
            })
            .await?;
        Ok((updated, Some(blob_update)))
    }

    /// Sets a server's status, reflecting the provisioning lifecycle.
    pub async fn set_server_status(
        &self,
        team_id: &str,
        server_id: &str,
        status: ServerStatus,
    ) -> Result<BlobUpdate> {
        self.update_server(team_id, server_id, move |server| {
            server.status = status;
        })
        .await
    }

    /// Records the access the app holds on the host of a server being provisioned.
    pub async fn set_host_access(
        &self,
        team_id: &str,
        server_id: &str,
        access: HostAccess,
    ) -> Result<BlobUpdate> {
        self.update_server(team_id, server_id, move |server| {
            server.host_access = access;
        })
        .await
    }

    /// Records that a DNS-01 token for `credential` is deposited on the
    /// server, once: registering it again after a token replacement leaves the
    /// list as is.
    pub async fn register_dns01_credential(
        &self,
        team_id: &str,
        server_id: &str,
        credential: crate::domain::dns01::provider::Dns01Credential,
    ) -> Result<BlobUpdate> {
        self.update_server(team_id, server_id, move |server| {
            if !server.dns_providers.contains(&credential) {
                server.dns_providers.push(credential);
            }
        })
        .await
    }
}
