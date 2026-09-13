//! Internal, versioned publication of application-only site secrets.
//! Recovery and mounting in ordinary deployments are separate operations.
use crate::domain::servers::provisioning::known_hosts;
use crate::domain::{
    integrations::model::{IntegrationCapability, IntegrationType},
    teams::{
        envelope::TeamPayload,
        error::{Result, TeamError},
        model::Server,
        service::{BlobUpdate, TeamService},
    },
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, HashSet};

pub mod lease;
pub mod remote;
#[cfg(test)]
mod ssh_tests;
#[cfg(test)]
mod tests;

/// Ancestors the publisher accepts in one request (`MAX_PREDECESSORS` in
/// `secret_publish.py`). Every earlier emission of a site is an ancestor of the next
/// one, so issuance stops there: a head with more could never be published.
pub const MAX_EMISSION_PREDECESSORS: usize = 4096;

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
    /// The site's head emissions when this one was issued, losing branches included.
    /// Only direct parents are stored, so the team blob grows linearly with issuance;
    /// the complete ancestry is derived for the publisher.
    pub parents: Vec<String>,
}

/// What the publisher receives: an emission with its complete ancestry, which the
/// publisher compares with the emission it currently holds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretPublication {
    pub id: String,
    pub site_id: String,
    pub value: SecretValue,
    pub team_generation: u64,
    pub incident_ids: Vec<String>,
    pub predecessors: Vec<String>,
    /// SSH host key fingerprints of the machines under a host compromise, checked
    /// against the key the server presents once connected and never sent to the
    /// publisher.
    #[serde(skip)]
    pub compromised_hosts: Vec<String>,
}

/// The resource an administrator names when declaring an incident.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum IncidentScope {
    Site(String),
    Server(String),
    /// A VPS provider integration, whose credential controls every server created
    /// through it.
    Integration(String),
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

/// What a recorded incident covers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IncidentCoverage {
    Site(String),
    /// Every server record reaching the machine at `address`, whichever record the
    /// declaration named: the same machine registered twice is compromised through
    /// both. The port is left out, so another SSH port on that address is covered too.
    /// `fingerprint` is the SSH host key the declaring device pinned for that record,
    /// if any: a record whose pinned or presented key matches it reaches the same
    /// machine behind another address or alias.
    Host {
        server: String,
        address: String,
        fingerprint: Option<String>,
    },
    /// Every site deploying from the image repository: a compromised repository or
    /// package writer reaches all of them, whichever site the declaration named.
    Channel {
        repository: String,
    },
    /// Every server created through the integration or linked to it, plus the ones
    /// it held when the incident was declared: detaching a server or deleting the
    /// integration does not take a machine out of the provider's reach.
    Integration {
        id: String,
        servers: Vec<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretIncident {
    pub id: String,
    pub coverage: IncidentCoverage,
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
    /// Emissions accumulate, so issuance stops at the team blob growth budget, which
    /// keeps room for the incident declarations that are never refused.
    pub async fn generate_app_secret(
        &self,
        team: &str,
        server: &str,
        site: &str,
    ) -> Result<(String, BlobUpdate)> {
        self.teams
            .mutate_as_admin_within_growth_budget(team, |payload, _| {
                require_site(payload, server, site)?;
                require_publication_trust(payload, site)?;
                let parents = issuance_parents(payload, site)?;
                let mut random = [0u8; 32];
                getrandom::fill(&mut random).map_err(|_| {
                    TeamError::InvalidInput("Cannot generate an application secret".into())
                })?;
                let value = SecretValue(random.iter().map(|byte| format!("{byte:02x}")).collect());
                let id = uuid::Uuid::new_v4().to_string();
                payload.site_secret_emissions.push(SecretEmission {
                    id: id.clone(),
                    site_id: site.into(),
                    value,
                    team_generation: payload.rotation_generation,
                    incident_ids: relevant_incidents(payload, site),
                    parents,
                });
                Ok(id)
            })
            .await
    }

    /// Re-read the signed, encrypted state; never publish an uncommitted value. Hold
    /// the returned lease until the remote publication ends: no incident declaration
    /// completes while it is held.
    pub async fn publication(
        &self,
        team: &str,
        server: &str,
        site: &str,
    ) -> Result<(SecretPublication, lease::PublicationLease)> {
        let lease = lease::publication(team).await;
        let decrypted = self.teams.get_team_payload(team).await?;
        if !decrypted.is_admin {
            return Err(TeamError::NotAdmin("Publish site secrets".into()));
        }
        require_site(&decrypted.payload, server, site)?;
        if self
            .reaches_compromised_host(&decrypted.payload, server)
            .await?
        {
            return Err(TeamError::InvalidInput(
                "Site-secret integrity recovery is required before publication".into(),
            ));
        }
        let SecretStatus::Ready(id) = status(&decrypted.payload, site) else {
            return Err(TeamError::InvalidInput(
                "No unambiguous, trusted secret is ready for publication".into(),
            ));
        };
        let emissions = site_emissions(&decrypted.payload, site);
        let head = emissions
            .iter()
            .find(|emission| emission.id == id)
            .ok_or_else(|| TeamError::InvalidInput("Secret emission not found".into()))?;
        let publication = SecretPublication {
            id: head.id.clone(),
            site_id: head.site_id.clone(),
            value: head.value.clone(),
            team_generation: head.team_generation,
            incident_ids: head.incident_ids.clone(),
            predecessors: ancestry(&emissions, head),
            compromised_hosts: compromised_hosts(&decrypted.payload),
        };
        Ok((publication, lease))
    }

    pub async fn get_status(&self, team: &str, server: &str, site: &str) -> Result<SecretStatus> {
        let decrypted = self.teams.get_team_payload(team).await?;
        if !decrypted.is_admin {
            return Err(TeamError::NotAdmin("Read site secret status".into()));
        }
        require_site(&decrypted.payload, server, site)?;
        if self
            .reaches_compromised_host(&decrypted.payload, server)
            .await?
        {
            return Ok(SecretStatus::RecoveryRequired);
        }
        Ok(status(&decrypted.payload, site))
    }

    /// Whether this device pinned, for `server`, the SSH host key of a machine under a
    /// host compromise: the record then reaches that machine under another address.
    async fn reaches_compromised_host(&self, payload: &TeamPayload, server: &str) -> Result<bool> {
        let compromised = compromised_hosts(payload);
        if compromised.is_empty() {
            return Ok(false);
        }
        Ok(known_hosts::pinned_fingerprint(self.teams.pool(), server)
            .await?
            .is_some_and(|fingerprint| compromised.contains(&fingerprint)))
    }

    /// Incidents are immutable additive records. This slice has no acknowledgement
    /// shortcut: integrity recovery must precede any replacement publication. A
    /// declaration waits for this device's publications in flight ([`lease`]), and is
    /// persisted whatever the size of the team blob (ADR 0024).
    pub async fn declare_incident(
        &self,
        team: &str,
        scope: IncidentScope,
        kind: IncidentKind,
    ) -> Result<BlobUpdate> {
        // The SSH host key this device pinned for a compromised server identifies the
        // machine behind any other address or alias it is registered under.
        let host_fingerprint = match (&kind, &scope) {
            (IncidentKind::HostCompromise, IncidentScope::Server(id)) => {
                known_hosts::pinned_fingerprint(self.teams.pool(), id).await?
            }
            _ => None,
        };
        let _exclusive = lease::exclusive(team).await;
        let ((), update) = self
            .teams
            .mutate_as_admin(team, |payload, _| {
                let coverage = incident_coverage(payload, scope, &kind, host_fingerprint)?;
                payload.site_secret_incidents.push(SecretIncident {
                    id: uuid::Uuid::new_v4().to_string(),
                    coverage,
                    kind,
                });
                Ok(())
            })
            .await?;
        Ok(update)
    }
}

/// Resolves what a declaration covers. Disclosure and process compromise name an
/// active site; a deployment channel incident names one of its sites and covers the
/// image repository they deploy from; a host compromise names a server and covers the
/// machine at its address; and a provider credential names the VPS provider
/// integration holding it.
fn incident_coverage(
    payload: &TeamPayload,
    scope: IncidentScope,
    kind: &IncidentKind,
    host_fingerprint: Option<String>,
) -> Result<IncidentCoverage> {
    let active_site = |id: &str| {
        payload
            .deployment_sites
            .iter()
            .find(|site| site.id == id && !site.removed)
    };
    let coverage = match (kind, scope) {
        (IncidentKind::Disclosure | IncidentKind::ProcessCompromise, IncidentScope::Site(id))
            if active_site(&id).is_some() =>
        {
            IncidentCoverage::Site(id)
        }
        (IncidentKind::DeploymentChannel, IncidentScope::Site(id)) => match active_site(&id) {
            Some(site) => IncidentCoverage::Channel {
                repository: site.configuration.repository.clone(),
            },
            None => return Err(scope_mismatch()),
        },
        (IncidentKind::HostCompromise, IncidentScope::Server(id)) => {
            match payload.servers.iter().find(|record| record.id == id) {
                Some(record) => IncidentCoverage::Host {
                    address: host_address(&record.ip),
                    fingerprint: host_fingerprint,
                    server: id,
                },
                None => return Err(scope_mismatch()),
            }
        }
        (IncidentKind::ProviderCredential, IncidentScope::Integration(id))
            if holds_vps_credential(payload, &id) =>
        {
            let mut servers: Vec<_> = payload
                .servers
                .iter()
                .filter(|server| created_or_linked_by(server, &id))
                .map(|server| server.id.clone())
                .collect();
            servers.sort();
            IncidentCoverage::Integration { id, servers }
        }
        _ => return Err(scope_mismatch()),
    };
    Ok(coverage)
}

fn scope_mismatch() -> TeamError {
    TeamError::InvalidInput("Incident scope does not match its affected resource".into())
}

/// Whether `integration` holds a VPS provider credential: a live VPS integration, or
/// a deleted one whose servers still carry its provenance.
fn holds_vps_credential(payload: &TeamPayload, integration: &str) -> bool {
    let vps = |provider: IntegrationType| {
        provider
            .capabilities()
            .contains(&IntegrationCapability::VpsProvider)
    };
    payload
        .integrations
        .iter()
        .any(|candidate| candidate.id == integration && vps(candidate.provider))
        || payload.servers.iter().any(|server| {
            server.provisioning_integration_id.as_deref() == Some(integration)
                && server.provider.is_some_and(vps)
        })
}

fn created_or_linked_by(server: &Server, integration: &str) -> bool {
    server.integration_id.as_deref() == Some(integration)
        || server.provisioning_integration_id.as_deref() == Some(integration)
}

/// SSH host key fingerprints of the machines under a host compromise, as the declaring
/// devices pinned them.
fn compromised_hosts(payload: &TeamPayload) -> Vec<String> {
    payload
        .site_secret_incidents
        .iter()
        .filter_map(|incident| match &incident.coverage {
            IncidentCoverage::Host {
                fingerprint: Some(fingerprint),
                ..
            } => Some(fingerprint.clone()),
            _ => None,
        })
        .collect()
}

/// The machine a server record reaches: the canonical form of its IP address, or its
/// lowercased host name, so that two records of one machine yield the same address.
fn host_address(ip: &str) -> String {
    let ip = ip.trim();
    match ip.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V6(v6)) => v6
            .to_ipv4_mapped()
            .map_or_else(|| v6.to_string(), |v4| v4.to_string()),
        Ok(address) => address.to_string(),
        Err(_) => ip.trim_end_matches('.').to_ascii_lowercase(),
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
    let deployment = payload
        .deployment_sites
        .iter()
        .find(|candidate| candidate.id == site);
    let server = deployment.and_then(|deployment| {
        payload
            .servers
            .iter()
            .find(|candidate| candidate.id == deployment.server_id)
    });
    let mut ids: Vec<_> = payload
        .site_secret_incidents
        .iter()
        .filter(|incident| match &incident.coverage {
            IncidentCoverage::Site(id) => id == site,
            IncidentCoverage::Host {
                server: id,
                address,
                ..
            } => {
                deployment.is_some_and(|deployment| &deployment.server_id == id)
                    || server.is_some_and(|server| {
                        !address.is_empty() && host_address(&server.ip) == *address
                    })
            }
            IncidentCoverage::Channel { repository } => deployment
                .is_some_and(|deployment| &deployment.configuration.repository == repository),
            IncidentCoverage::Integration { id, servers } => {
                server.is_some_and(|server| created_or_linked_by(server, id))
                    || deployment.is_some_and(|deployment| servers.contains(&deployment.server_id))
            }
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

fn site_emissions<'a>(payload: &'a TeamPayload, site: &str) -> Vec<&'a SecretEmission> {
    payload
        .site_secret_emissions
        .iter()
        .filter(|emission| emission.site_id == site)
        .collect()
}

/// The parents of a new emission: the site's current heads. Every earlier emission
/// becomes its ancestor, so issuance stops where the publisher's ancestry limit would
/// leave the new head unpublishable.
fn issuance_parents(payload: &TeamPayload, site: &str) -> Result<Vec<String>> {
    let emissions = site_emissions(payload, site);
    if emissions.len() > MAX_EMISSION_PREDECESSORS {
        return Err(TeamError::InvalidInput(
            "This site has too many earlier application secrets to publish a new one".into(),
        ));
    }
    let mut parents: Vec<_> = heads(&emissions)
        .into_iter()
        .map(|emission| emission.id.clone())
        .collect();
    parents.sort();
    Ok(parents)
}

/// The emissions no other emission names as a parent.
fn heads<'a>(emissions: &[&'a SecretEmission]) -> Vec<&'a SecretEmission> {
    let named: HashSet<&str> = emissions
        .iter()
        .flat_map(|emission| emission.parents.iter().map(String::as_str))
        .collect();
    emissions
        .iter()
        .filter(|emission| !named.contains(emission.id.as_str()))
        .copied()
        .collect()
}

/// Every emission `head` descends from through the recorded parents, sorted.
fn ancestry(emissions: &[&SecretEmission], head: &SecretEmission) -> Vec<String> {
    let parents: HashMap<&str, &[String]> = emissions
        .iter()
        .map(|emission| (emission.id.as_str(), emission.parents.as_slice()))
        .collect();
    let mut ancestors = BTreeSet::new();
    let mut pending: Vec<&str> = head.parents.iter().map(String::as_str).collect();
    while let Some(id) = pending.pop() {
        if ancestors.insert(id.to_owned())
            && let Some(next) = parents.get(id)
        {
            pending.extend(next.iter().map(String::as_str));
        }
    }
    ancestors.into_iter().collect()
}

pub fn status(payload: &TeamPayload, site: &str) -> SecretStatus {
    if require_publication_trust(payload, site).is_err() {
        return SecretStatus::RecoveryRequired;
    }
    let emissions = site_emissions(payload, site);
    let incidents = relevant_incidents(payload, site);
    if emissions
        .iter()
        .any(|e| e.team_generation != payload.rotation_generation || e.incident_ids != incidents)
    {
        return SecretStatus::RecoveryRequired;
    }
    match heads(&emissions).as_slice() {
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

/// Adds the emissions and incidents `source` holds and `target` lacks. Both sets are
/// additive and immutable (ADR 0023), so no reconciliation may leave one behind.
/// Returns whether anything was added.
pub fn carry_immutable_records(target: &mut TeamPayload, source: &TeamPayload) -> bool {
    fn carry<T: Clone>(target: &mut Vec<T>, source: &[T], id: impl Fn(&T) -> &str) -> bool {
        let known: HashSet<String> = target.iter().map(|record| id(record).to_owned()).collect();
        let missing: Vec<T> = source
            .iter()
            .filter(|record| !known.contains(id(record)))
            .cloned()
            .collect();
        let carried = !missing.is_empty();
        target.extend(missing);
        carried
    }
    let emissions = carry(
        &mut target.site_secret_emissions,
        &source.site_secret_emissions,
        |emission| emission.id.as_str(),
    );
    let incidents = carry(
        &mut target.site_secret_incidents,
        &source.site_secret_incidents,
        |incident| incident.id.as_str(),
    );
    emissions || incidents
}
