//! Team-owned deployment targets; local checkout paths never enter the blob.
use super::SiteRequest;
use crate::domain::dns01::binding::{Dns01Error, Dns01Request, bind_dns01};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum DeploymentEnvironment {
    Production,
    /// One preview per labeled pull request, each served under the site's
    /// domain as `pr-<number>.<domain>`.
    Preview,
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
    /// Whether this site takes any host port `request` would take as a site
    /// of `environment`.
    fn takes_any(&self, environment: &DeploymentEnvironment, request: &SiteRequest) -> bool {
        let taken = ports(&self.environment, &self.configuration);
        ports(environment, request)
            .iter()
            .any(|port| taken.contains(port))
    }

    /// The hostnames the site serves: its domain, or every name under a
    /// preview domain.
    fn serves(&self, environment: &DeploymentEnvironment, domain: &str) -> bool {
        let under = |name: &str, base: &str| name.ends_with(&format!(".{base}"));
        let own = &self.configuration.domain;
        own == domain
            || (self.environment == DeploymentEnvironment::Preview && under(domain, own))
            || (*environment == DeploymentEnvironment::Preview && under(own, domain))
    }

    pub fn request(&self) -> SiteRequest {
        let mut request = self.configuration.clone();
        request.id.clone_from(&self.id);
        request
    }
}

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

/// The host ports a site takes: its two colours, or its preview range.
fn ports(environment: &DeploymentEnvironment, request: &SiteRequest) -> Vec<u16> {
    match environment {
        DeploymentEnvironment::Production => vec![request.blue_port, request.green_port],
        DeploymentEnvironment::Preview => request.preview_ports().collect(),
    }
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
        environment: DeploymentEnvironment,
        project_name: String,
        dns01: Option<Dns01Request>,
    ) -> std::result::Result<(DeploymentSite, BlobUpdate), SiteLinkError> {
        if configuration.dns01.is_some() || configuration.tunneled {
            return Err(TeamError::InvalidInput(
                "A site's DNS-01 binding and tunnel are derived when the site is linked".into(),
            )
            .into());
        }
        match environment {
            DeploymentEnvironment::Production => configuration.validate(),
            DeploymentEnvironment::Preview => configuration.validate_preview(),
        }
        .map_err(|e| TeamError::InvalidInput(e.to_string()))?;
        if environment == DeploymentEnvironment::Preview && dns01.is_some() {
            return Err(TeamError::InvalidInput(
                "A preview takes its certificate when its route loads, without DNS-01".into(),
            )
            .into());
        }
        let mut refused = None;
        let linked = self.teams.mutate_as_admin_within_growth_budget(team_id, |payload, _| {
            let server = payload.servers.iter().find(|s| s.id == server_id)
                .ok_or_else(|| TeamError::InvalidInput("Server not found".into()))?;
            if server.managed_username.as_deref() != Some("deploy") {
                return Err(TeamError::InvalidInput("This deployment path requires a provisioned server".into()));
            }
            // Cloudflare's free edge certificate covers one level under the
            // zone, never `pr-<n>.<domain>`.
            if environment == DeploymentEnvironment::Preview && server.tunnel.is_some() {
                return Err(TeamError::InvalidInput("Previews need an exposed server: a tunneled server's free certificate covers no preview domain".into()));
            }
            // A tunneled server opens no public port, so its sites are served
            // through its tunnel, and only once that tunnel exists.
            if let Some(tunnel) = &server.tunnel {
                if tunnel.tunnel_id.is_none() {
                    return Err(TeamError::InvalidInput("Provision the server before linking a site to its tunnel".into()));
                }
                if dns01.is_some() {
                    return Err(TeamError::InvalidInput("A tunneled site takes no certificate: Cloudflare's edge ends its TLS".into()));
                }
                if configuration.domain == tunnel.ssh_hostname() {
                    return Err(TeamError::InvalidInput("A site never takes the server's SSH hostname".into()));
                }
                configuration.tunneled = true;
            }
            if payload.deployment_sites.iter().any(|site| !site.removed && site.server_id == server_id &&
                (site.configuration.id == configuration.id || site.serves(&environment, &configuration.domain) ||
                 site.takes_any(&environment, &configuration))) {
                return Err(TeamError::InvalidInput("Site name, domain or ports already belong to another site on this server".into()));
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
                environment, project_name, configuration,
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
        let site = decrypted
            .payload
            .deployment_sites
            .into_iter()
            .find(|site| site.id == id && site.server_id == server_id)
            .ok_or_else(site_not_found)?;
        if site.removal_requested || site.removed {
            return Err(TeamError::InvalidInput(
                "Site removal has been requested; this identity cannot deploy again".into(),
            ));
        }
        Ok(site)
    }

    pub async fn request_removal(
        &self,
        team_id: &str,
        server_id: &str,
        id: &str,
    ) -> Result<(DeploymentSite, BlobUpdate)> {
        self.teams
            .mutate_as_admin(team_id, |payload, _| {
                let site = find_mut(payload, server_id, id)?;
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
                let site = find_mut(payload, server_id, id)?;
                if !site.removal_requested {
                    return Err(TeamError::InvalidInput(
                        "Site removal was not requested".into(),
                    ));
                }
                site.removed = true;
                Ok(())
            })
            .await?;
        Ok(update)
    }
}

/// Removal-requested sites keep their route until their removal finishes, so
/// only a removed site leaves the tunnel.
pub fn tunneled_hostnames(payload: &TeamPayload, server_id: &str) -> Vec<String> {
    payload
        .deployment_sites
        .iter()
        .filter(|site| site.server_id == server_id && !site.removed && site.configuration.tunneled)
        .map(|site| site.configuration.domain.clone())
        .collect()
}

fn site_not_found() -> TeamError {
    TeamError::InvalidInput("Deployment site not found on this server".into())
}

fn find_mut<'a>(
    payload: &'a mut TeamPayload,
    server_id: &str,
    id: &str,
) -> Result<&'a mut DeploymentSite> {
    payload
        .deployment_sites
        .iter_mut()
        .find(|site| site.id == id && site.server_id == server_id)
        .ok_or_else(site_not_found)
}
