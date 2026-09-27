//! Team-owned production targets; local checkout paths never enter the blob.
use super::SiteRequest;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum DeploymentEnvironment {
    Production,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DeploymentSite {
    /// Permanent deployment identity, distinct from the form's human-readable id.
    pub id: String,
    pub server_id: String,
    pub environment: DeploymentEnvironment,
    /// Originating checkout name for devices that do not have that local project.
    pub project_name: String,
    /// Immutable configuration, stored as one CRDT leaf.
    pub configuration: SiteRequest,
    /// Monotone lifecycle flags. Records remain in the blob after removal.
    pub removal_requested: bool,
    pub removed: bool,
    pub created_at: String,
}

impl DeploymentSite {
    pub fn request(&self) -> SiteRequest {
        let mut request = self.configuration.clone();
        request.id.clone_from(&self.id);
        request
    }
}

use crate::domain::dns01::binding::{Dns01Error, Dns01Request, bind_dns01};
use crate::domain::teams::{
    envelope::TeamPayload,
    error::{Result, TeamError},
    service::{BlobUpdate, TeamService},
};

/// Why a site was not linked.
#[derive(Debug, thiserror::Error)]
pub enum SiteLinkError {
    #[error(transparent)]
    Team(#[from] TeamError),
    #[error(transparent)]
    Dns01(#[from] Dns01Error),
}

pub struct DeploymentSiteService {
    teams: TeamService,
}

impl DeploymentSiteService {
    pub fn new(teams: TeamService) -> Self {
        Self { teams }
    }

    /// The supplied id is a human-readable name; remote identities are fresh UUIDs.
    /// A site taking DNS-01 is bound against the server as the blob holds
    /// it, and a refusal leaves the blob untouched.
    pub async fn link(
        &self,
        team_id: &str,
        server_id: &str,
        mut configuration: SiteRequest,
        project_name: String,
        dns01: Option<Dns01Request>,
    ) -> std::result::Result<(DeploymentSite, BlobUpdate), SiteLinkError> {
        if configuration.dns01.is_some() {
            return Err(TeamError::InvalidInput(
                "A site's DNS-01 binding is derived when the site is linked".into(),
            )
            .into());
        }
        configuration
            .validate()
            .map_err(|e| TeamError::InvalidInput(e.to_string()))?;
        let mut refused = None;
        let linked = self.teams.mutate_as_admin_within_growth_budget(team_id, |payload, _| {
            let server = payload.servers.iter().find(|s| s.id == server_id)
                .ok_or_else(|| TeamError::InvalidInput("Server not found".into()))?;
            if server.managed_username.as_deref() != Some("deploy") || server.tunnel.is_some() {
                return Err(TeamError::InvalidInput("This deployment path requires a provisioned server without a tunnel".into()));
            }
            let ports = [configuration.blue_port, configuration.green_port];
            if payload.deployment_sites.iter().any(|site| !site.removed && site.server_id == server_id &&
                (site.configuration.id == configuration.id || site.configuration.domain == configuration.domain ||
                 ports.contains(&site.configuration.blue_port) || ports.contains(&site.configuration.green_port))) {
                return Err(TeamError::InvalidInput("Site name, domain or ports already belong to another production environment".into()));
            }
            if let Some(request) = dns01 {
                match bind_dns01(request.derivation, &server.dns_providers, request.acme_email.as_deref()) {
                    Ok(bound) => configuration.dns01 = Some(bound),
                    Err(refusal) => {
                        let reason = refusal.to_string();
                        refused = Some(refusal);
                        return Err(TeamError::InvalidInput(reason));
                    }
                }
                configuration
                    .validate()
                    .map_err(|e| TeamError::InvalidInput(e.to_string()))?;
            }
            let site = DeploymentSite {
                id: uuid::Uuid::new_v4().to_string(), server_id: server_id.into(),
                environment: DeploymentEnvironment::Production, project_name, configuration,
                removal_requested: false, removed: false, created_at: crate::infra::now_rfc3339(),
            };
            payload.deployment_sites.push(site.clone());
            Ok(site)
        }).await;
        match (linked, refused) {
            (Err(_), Some(refusal)) => Err(refusal.into()),
            (linked, _) => Ok(linked?),
        }
    }

    /// Loading a shared target never looks up its originating local checkout.
    pub async fn get_active(
        &self,
        team_id: &str,
        server_id: &str,
        id: &str,
    ) -> Result<DeploymentSite> {
        let decrypted = self.teams.get_team_payload(team_id).await?;
        if !decrypted.is_admin {
            return Err(TeamError::NotAdmin("Manage deployment sites".into()));
        }
        let site = find(&decrypted.payload, server_id, id)?;
        if site.removal_requested || site.removed {
            return Err(TeamError::InvalidInput(
                "Site removal has been requested; this identity cannot deploy again".into(),
            ));
        }
        Ok(site.clone())
    }

    pub async fn request_removal(
        &self,
        team_id: &str,
        server_id: &str,
        id: &str,
    ) -> Result<(DeploymentSite, BlobUpdate)> {
        self.teams
            .mutate_as_admin(team_id, |payload, _| {
                find(payload, server_id, id)?;
                let site = payload
                    .deployment_sites
                    .iter_mut()
                    .find(|s| s.id == id)
                    .expect("site checked");
                site.removal_requested = true;
                Ok(site.clone())
            })
            .await
    }

    pub async fn finish_removal(
        &self,
        team_id: &str,
        server_id: &str,
        id: &str,
    ) -> Result<BlobUpdate> {
        let ((), update) = self
            .teams
            .mutate_as_admin(team_id, |payload, _| {
                let site = find(payload, server_id, id)?;
                if !site.removal_requested {
                    return Err(TeamError::InvalidInput(
                        "Site removal was not requested".into(),
                    ));
                }
                payload
                    .deployment_sites
                    .iter_mut()
                    .find(|s| s.id == id)
                    .expect("site checked")
                    .removed = true;
                Ok(())
            })
            .await?;
        Ok(update)
    }
}

fn find<'a>(payload: &'a TeamPayload, server_id: &str, id: &str) -> Result<&'a DeploymentSite> {
    payload
        .deployment_sites
        .iter()
        .find(|s| s.id == id && s.server_id == server_id)
        .ok_or_else(|| TeamError::InvalidInput("Deployment site not found on this server".into()))
}
