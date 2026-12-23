//! Server business logic service.

use super::model::{
    AddCustomServerParams, AddProviderServerParams, CreateServerParams, ServerRegion, ServerSize,
};
use super::providers::{self, CloudProviderImpl};
use crate::domain::integrations::credentials::IntegrationCredentials;
use crate::domain::integrations::model::IntegrationType;
use crate::domain::integrations::providers::cloudflare::{self, CloudflareZone};
use crate::domain::servers::error::{Result, ServerError};
use crate::domain::servers::provisioning::key_rotation::RotatedKeys;
use crate::domain::teams::envelope::TeamPayload;
use crate::domain::teams::model::{HostAccess, Server, ServerStatus};
use crate::domain::teams::service::{BlobUpdate, TeamService};

mod creation;
mod integrations;
mod provisioning;
mod rotation;
#[cfg(test)]
mod tests;
mod tunnels;

fn find_server(servers: Vec<Server>, server_id: &str) -> Result<Server> {
    servers
        .into_iter()
        .find(|s| s.id == server_id)
        .ok_or_else(|| ServerError::InvalidInput(format!("Server {server_id} not found")))
}

/// Service for server CRUD operations.
/// All mutations go through the encrypted team blob.
pub struct ServerService {
    team_service: TeamService,
}

impl ServerService {
    pub fn new(team_service: TeamService) -> Self {
        Self { team_service }
    }

    /// Lists all servers for a team (sensitive fields stripped).
    pub async fn list_servers(&self, team_id: &str) -> Result<Vec<Server>> {
        let decrypted = self
            .team_service
            .get_team_payload(team_id)
            .await
            .map_err(ServerError::from)?;
        Ok(decrypted
            .payload
            .servers
            .into_iter()
            .map(Server::strip_sensitive)
            .collect())
    }

    /// Deletes a server (and from the cloud provider if applicable, best-effort).
    pub async fn delete_server(&self, team_id: &str, server_id: &str) -> Result<BlobUpdate> {
        let decrypted = self
            .team_service
            .get_team_payload(team_id)
            .await
            .map_err(ServerError::from)?;

        let sid = server_id.to_string();
        let ((), blob_update) = self
            .team_service
            .mutate_as_admin(team_id, move |payload, _| {
                if payload
                    .deployment_sites
                    .iter()
                    .any(|site| site.server_id == sid && !site.removed)
                {
                    return Err(crate::domain::teams::error::TeamError::InvalidInput(
                        "Remove the server's deployment sites before deleting it".into(),
                    ));
                }
                let before = payload.servers.len();
                payload.servers.retain(|s| s.id != sid);
                if payload.servers.len() == before {
                    return Err(crate::domain::teams::error::TeamError::InvalidInput(
                        format!("Server {} not found", sid),
                    ));
                }
                Ok(())
            })
            .await
            .map_err(ServerError::from)?;

        if let Some(srv) = decrypted.payload.servers.iter().find(|s| s.id == server_id) {
            self.best_effort_provider_delete(team_id, srv).await;
            self.best_effort_tunnel_delete(team_id, srv).await;
        }

        Ok(blob_update)
    }

    /// Renames a server. The name is trimmed and must be non-empty. Returns the
    /// blob update to broadcast so peers see the new name.
    pub async fn rename_server(
        &self,
        team_id: &str,
        server_id: &str,
        name: String,
    ) -> Result<BlobUpdate> {
        let name = name.trim().to_string();
        if name.is_empty() {
            return Err(ServerError::InvalidInput(
                "Server name cannot be empty".to_string(),
            ));
        }

        self.update_server(team_id, server_id, move |server| {
            server.name = name;
        })
        .await
    }

    /// Returns a server by id with its credentials intact (for provisioning).
    pub async fn get_server(&self, team_id: &str, server_id: &str) -> Result<Server> {
        let decrypted = self
            .team_service
            .get_team_payload(team_id)
            .await
            .map_err(ServerError::from)?;
        find_server(decrypted.payload.servers, server_id)
    }

    /// Like [`Self::get_server`], but refuses a non-admin identity for `action`
    /// before the caller acts on the host: the blob write that would refuse it
    /// comes only after the host has changed.
    pub async fn get_server_for_admin(
        &self,
        team_id: &str,
        server_id: &str,
        action: &str,
    ) -> Result<Server> {
        let decrypted = self
            .team_service
            .get_team_payload(team_id)
            .await
            .map_err(ServerError::from)?;
        if !decrypted.is_admin {
            return Err(
                crate::domain::teams::error::TeamError::NotAdmin(action.to_string()).into(),
            );
        }
        find_server(decrypted.payload.servers, server_id)
    }

    /// Applies `mutate` to the server `server_id` under the admin blob lock and
    /// returns the blob update, the shared body of the rotation-state setters.
    async fn update_server(
        &self,
        team_id: &str,
        server_id: &str,
        mutate: impl FnOnce(&mut Server) + Send,
    ) -> Result<BlobUpdate> {
        self.mutate_server(team_id, server_id, |server, _| mutate(server))
            .await
            .map(|(_, update)| update)
    }

    /// Read the generation under the same admin lock as the server mutation.
    async fn mutate_server<T>(
        &self,
        team_id: &str,
        server_id: &str,
        mutate: impl FnOnce(&mut Server, u64) -> T + Send,
    ) -> Result<(T, BlobUpdate)> {
        self.team_service
            .mutate_as_admin(team_id, move |payload, _| {
                let generation = payload.rotation_generation;
                let server = payload
                    .servers
                    .iter_mut()
                    .find(|s| s.id == server_id)
                    .ok_or_else(|| {
                        crate::domain::teams::error::TeamError::InvalidInput(format!(
                            "Server {server_id} not found"
                        ))
                    })?;

                Ok(mutate(server, generation))
            })
            .await
            .map_err(ServerError::from)
    }
}
