//! Internal, versioned publication of application-only site secrets.
//! Recovery and mounting in ordinary deployments are separate operations.
use crate::domain::teams::{
    envelope::TeamPayload,
    error::{Result, TeamError},
    service::{BlobUpdate, TeamService},
};
use serde::{Deserialize, Serialize};

pub mod remote;
#[cfg(test)]
mod ssh_tests;
#[cfg(test)]
mod tests;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SecretValue(String);

impl std::fmt::Debug for SecretValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SecretValue([REDACTED])")
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretEmission {
    pub id: String,
    pub site_id: String,
    pub value: SecretValue,
    pub team_generation: u64,
    pub incident_ids: Vec<String>,
    /// Every emission observed before this issuance, including losing branches.
    pub predecessors: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum IncidentScope {
    Site(String),
    Server(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum IncidentKind {
    Disclosure,
    ProcessCompromise,
    HostCompromise,
    DeploymentChannel,
    ProviderCredential,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretIncident {
    pub id: String,
    pub scope: IncidentScope,
    pub kind: IncidentKind,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, specta::Type)]
#[serde(tag = "kind", content = "emissionId", rename_all = "camelCase")]
pub enum SecretStatus {
    Missing,
    Ready(String),
    ConcurrentIssuances,
    RecoveryRequired,
}

pub struct SiteSecretService {
    teams: TeamService,
}

impl SiteSecretService {
    pub fn new(teams: TeamService) -> Self {
        Self { teams }
    }

    /// Persist the immutable emission before a caller can obtain its publication.
    /// Only application-only APP_SECRET is supported; APP_KEY is never rotated here.
    pub async fn generate_app_secret(
        &self,
        team: &str,
        server: &str,
        site: &str,
    ) -> Result<(String, BlobUpdate)> {
        self.teams
            .mutate_as_admin(team, |payload, _| {
                require_site(payload, server, site)?;
                require_publication_trust(payload, site)?;
                let mut random = [0u8; 32];
                getrandom::fill(&mut random).map_err(|_| {
                    TeamError::InvalidInput("Cannot generate an application secret".into())
                })?;
                let value = SecretValue(random.iter().map(|byte| format!("{byte:02x}")).collect());
                let mut predecessors: Vec<_> = payload
                    .site_secret_emissions
                    .iter()
                    .filter(|emission| emission.site_id == site)
                    .map(|emission| emission.id.clone())
                    .collect();
                predecessors.sort();
                let id = uuid::Uuid::new_v4().to_string();
                payload.site_secret_emissions.push(SecretEmission {
                    id: id.clone(),
                    site_id: site.into(),
                    value,
                    team_generation: payload.rotation_generation,
                    incident_ids: relevant_incidents(payload, site),
                    predecessors,
                });
                Ok(id)
            })
            .await
    }

    /// Re-read the signed, encrypted state; never publish an uncommitted value.
    pub async fn publication(
        &self,
        team: &str,
        server: &str,
        site: &str,
    ) -> Result<SecretEmission> {
        let decrypted = self.teams.get_team_payload(team).await?;
        if !decrypted.is_admin {
            return Err(TeamError::NotAdmin("Publish site secrets".into()));
        }
        require_site(&decrypted.payload, server, site)?;
        let SecretStatus::Ready(id) = status(&decrypted.payload, site) else {
            return Err(TeamError::InvalidInput(
                "No unambiguous, trusted secret is ready for publication".into(),
            ));
        };
        decrypted
            .payload
            .site_secret_emissions
            .into_iter()
            .find(|e| e.id == id)
            .ok_or_else(|| TeamError::InvalidInput("Secret emission not found".into()))
    }

    pub async fn get_status(&self, team: &str, server: &str, site: &str) -> Result<SecretStatus> {
        let decrypted = self.teams.get_team_payload(team).await?;
        if !decrypted.is_admin {
            return Err(TeamError::NotAdmin("Read site secret status".into()));
        }
        require_site(&decrypted.payload, server, site)?;
        Ok(status(&decrypted.payload, site))
    }

    /// Incidents are immutable additive records. This slice has no acknowledgement
    /// shortcut: integrity recovery must precede any replacement publication.
    pub async fn declare_incident(
        &self,
        team: &str,
        scope: IncidentScope,
        kind: IncidentKind,
    ) -> Result<BlobUpdate> {
        let ((), update) = self
            .teams
            .mutate_as_admin(team, |payload, _| {
                let server_scope = matches!(
                    kind,
                    IncidentKind::HostCompromise | IncidentKind::ProviderCredential
                );
                match &scope {
                    IncidentScope::Server(id)
                        if server_scope
                            && payload.servers.iter().any(|server| &server.id == id) => {}
                    IncidentScope::Site(id)
                        if !server_scope
                            && payload
                                .deployment_sites
                                .iter()
                                .any(|site| &site.id == id && !site.removed) => {}
                    _ => {
                        return Err(TeamError::InvalidInput(
                            "Incident scope does not match its affected resource".into(),
                        ));
                    }
                }
                payload.site_secret_incidents.push(SecretIncident {
                    id: uuid::Uuid::new_v4().to_string(),
                    scope,
                    kind,
                });
                Ok(())
            })
            .await?;
        Ok(update)
    }
}

fn require_site(payload: &TeamPayload, server: &str, id: &str) -> Result<()> {
    let site = payload
        .deployment_sites
        .iter()
        .find(|site| site.id == id && site.server_id == server)
        .ok_or_else(|| {
            TeamError::InvalidInput("Deployment site not found on this server".into())
        })?;
    if site.removed || site.removal_requested {
        return Err(TeamError::InvalidInput(
            "Site removal prevents secret publication".into(),
        ));
    }
    if !payload.servers.iter().any(|candidate| {
        candidate.id == server
            && candidate.managed_username.as_deref() == Some("deploy")
            && candidate.tunnel.is_none()
    }) {
        return Err(TeamError::InvalidInput(
            "Secret publication requires a provisioned exposed server".into(),
        ));
    }
    Ok(())
}

fn relevant_incidents(payload: &TeamPayload, site: &str) -> Vec<String> {
    let server = payload
        .deployment_sites
        .iter()
        .find(|candidate| candidate.id == site)
        .map(|site| site.server_id.as_str());
    let mut ids: Vec<_> = payload
        .site_secret_incidents
        .iter()
        .filter(|incident| match &incident.scope {
            IncidentScope::Site(id) => id == site,
            IncidentScope::Server(id) => Some(id.as_str()) == server,
        })
        .map(|incident| incident.id.clone())
        .collect();
    ids.sort();
    ids
}

fn require_publication_trust(payload: &TeamPayload, site: &str) -> Result<()> {
    // Key rotation alone never proves host integrity after a member removal.
    // Initial publication into a previously exposed team is blocked too, until
    // the full recovery protocol can establish a new trusted host baseline.
    if payload.rotation_generation != 0 || !relevant_incidents(payload, site).is_empty() {
        return Err(TeamError::InvalidInput(
            "Site-secret integrity recovery is required before publication".into(),
        ));
    }
    Ok(())
}

pub fn status(payload: &TeamPayload, site: &str) -> SecretStatus {
    if require_publication_trust(payload, site).is_err() {
        return SecretStatus::RecoveryRequired;
    }
    let emissions: Vec<_> = payload
        .site_secret_emissions
        .iter()
        .filter(|e| e.site_id == site)
        .collect();
    if emissions.iter().any(|e| {
        e.team_generation != payload.rotation_generation
            || e.incident_ids != relevant_incidents(payload, site)
    }) {
        return SecretStatus::RecoveryRequired;
    }
    let heads: Vec<_> = emissions
        .iter()
        .filter(|emission| {
            !emissions
                .iter()
                .any(|other| other.predecessors.contains(&emission.id))
        })
        .collect();
    match heads.as_slice() {
        [] if emissions.is_empty() => SecretStatus::Missing,
        [emission] => SecretStatus::Ready(emission.id.clone()),
        _ => SecretStatus::ConcurrentIssuances,
    }
}

pub fn recovery_required(payload: &TeamPayload) -> bool {
    payload
        .deployment_sites
        .iter()
        .filter(|site| !site.removed)
        .any(|site| {
            let has_secret = payload
                .site_secret_emissions
                .iter()
                .any(|emission| emission.site_id == site.id);
            has_secret
                && matches!(
                    status(payload, &site.id),
                    SecretStatus::RecoveryRequired | SecretStatus::ConcurrentIssuances
                )
        })
}
