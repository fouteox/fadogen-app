//! Application boundary for shared, stateless production deployments.
use crate::commands::teams::{broadcast_and_notify, require_current_team_id, service_with_key};
use crate::domain::dns01::{
    binding::Dns01Request,
    derivation::{Dns01Derivation, Dns01Refusal, NsLookupError, derive_dns01_provider},
};
use crate::domain::integrations::providers::cloudflare;
use crate::domain::projects::service::ProjectService;
use crate::domain::servers::{
    deployment::{
        SiteDeployment, SiteRequest,
        secrets::{IncidentKind, IncidentScope, SecretStatus, SiteSecretService, remote},
        service,
        shared::{DeploymentEnvironment, DeploymentSite, DeploymentSiteService},
        workflow,
    },
    error::ServerError,
    service::ServerService,
};
use crate::domain::settings::repository as settings_repo;
use crate::domain::teams::model::{Server, TeamRole};
use crate::infra::dns::CloudflareNameserverLookup;
use crate::{AppState, error::Result};
use tauri::State;

async fn server(state: &AppState, team_id: &str, id: &str) -> Result<Server> {
    let teams = service_with_key(state)?;
    if teams.get_team(team_id).await?.role != TeamRole::Admin {
        return Err(ServerError::InvalidInput(
            "Only team administrators can manage deployed sites".into(),
        )
        .into());
    }
    Ok(ServerService::new(teams).get_server(team_id, id).await?)
}

/// Derives the DNS-01 provider of `domain` through Cloudflare's resolvers.
async fn derive(domain: &str) -> std::result::Result<Dns01Derivation, Dns01Refusal> {
    let lookup = CloudflareNameserverLookup::new().map_err(|e| Dns01Refusal::ResolutionFailed {
        name: domain.to_string(),
        cause: NsLookupError::Failed(e.to_string()),
    })?;
    derive_dns01_provider(&lookup, domain).await
}

fn sites(state: &AppState) -> Result<DeploymentSiteService> {
    Ok(DeploymentSiteService::new(service_with_key(state)?))
}

/// A production site: a preview environment deploys and removes each of its
/// previews through its own workflow only.
async fn production(
    state: &AppState,
    team_id: &str,
    server_id: &str,
    site_id: &str,
) -> Result<DeploymentSite> {
    let site = sites(state)?
        .get_active(team_id, server_id, site_id)
        .await?;
    if site.environment == DeploymentEnvironment::Preview {
        return Err(ServerError::InvalidInput(
            "A preview environment deploys each pull request through its workflow".into(),
        )
        .into());
    }
    Ok(site)
}

#[tauri::command]
#[specta::specta]
pub async fn prepare_production_proxy(
    server_id: String,
    image: String,
    state: State<'_, AppState>,
) -> Result<()> {
    let team_id = require_current_team_id(&state).await?;
    let server = server(&state, &team_id, &server_id).await?;
    let (_run_guard, cancel) =
        super::provisioning::ProvisioningGuard::register(&state.provisioning, &server_id)?;
    Ok(service::prepare_proxy(&state.db, &server, &image, &cancel).await?)
}

/// Links a site to a server. With `dns01`, the site obtains its certificate
/// through a DNS-01 challenge, before its domain points to the server: the
/// provider is derived from the NS records of the domain's zone, and the
/// server must hold that provider's token for the zone.
#[tauri::command]
#[specta::specta]
pub async fn link_http_site(
    server_id: String,
    site: SiteRequest,
    environment: DeploymentEnvironment,
    dns01: bool,
    state: State<'_, AppState>,
) -> Result<DeploymentSite> {
    let team_id = require_current_team_id(&state).await?;
    let server = server(&state, &team_id, &server_id).await?;
    let project = ProjectService::new(state.db.clone())
        .get_project(&site.project_id)
        .await?;
    let dns01 = if dns01 {
        Some(Dns01Request {
            derivation: derive(&site.domain).await,
            acme_email: settings_repo::get_acme_email(&state.db).await?,
        })
    } else {
        None
    };
    // The tunnel route comes first: it is idempotent, so a link refused
    // afterwards leaves a route the next attempt reuses, and a linked site
    // never lacks its route.
    // The server's guard keeps this device's tunnel writes from racing.
    let (_run_guard, _cancel) =
        super::provisioning::ProvisioningGuard::register(&state.provisioning, &server_id)?;
    // A preview is refused on a tunneled server by the link itself.
    if let (Some(tunnel), DeploymentEnvironment::Production) = (&server.tunnel, &environment) {
        let servers = ServerService::new(service_with_key(&state)?);
        let creds = servers
            .cloudflare_creds_for_tunnel(&team_id, &server_id)
            .await?;
        let others = servers
            .tunneled_site_hostnames(&team_id, &server_id)
            .await?;
        site.validate()?;
        cloudflare::route_site(&creds, tunnel, &site.domain, &others).await?;
    }
    let (site, update) = sites(&state)?
        .link(&team_id, &server_id, site, environment, project.name, dns01)
        .await?;
    broadcast_and_notify(&state, &team_id, Some(update)).await?;
    Ok(site)
}

#[tauri::command]
#[specta::specta]
pub async fn deploy_http_site(
    server_id: String,
    site_id: String,
    image: String,
    stateless_confirmed: bool,
    state: State<'_, AppState>,
) -> Result<SiteDeployment> {
    if !stateless_confirmed {
        return Err(ServerError::InvalidInput(
            "Confirm that this image serves HTTP without secrets, persistent volumes or migrations"
                .into(),
        )
        .into());
    }
    let team_id = require_current_team_id(&state).await?;
    let site = production(&state, &team_id, &server_id, &site_id).await?;
    let server = server(&state, &team_id, &server_id).await?;
    Ok(service::deploy(&state.db, &server, &site.request(), &image).await?)
}

#[tauri::command]
#[specta::specta]
pub async fn rollback_http_site(
    server_id: String,
    site_id: String,
    state: State<'_, AppState>,
) -> Result<SiteDeployment> {
    let team_id = require_current_team_id(&state).await?;
    production(&state, &team_id, &server_id, &site_id).await?;
    let server = server(&state, &team_id, &server_id).await?;
    Ok(service::rollback(&state.db, &server, &site_id).await?)
}

#[tauri::command]
#[specta::specta]
pub async fn list_http_sites(
    server_id: String,
    state: State<'_, AppState>,
) -> Result<Vec<SiteDeployment>> {
    let team_id = require_current_team_id(&state).await?;
    let server = server(&state, &team_id, &server_id).await?;
    Ok(service::list(&state.db, &server).await?)
}

#[tauri::command]
#[specta::specta]
pub async fn remove_http_site(
    server_id: String,
    site_id: String,
    state: State<'_, AppState>,
) -> Result<()> {
    let team_id = require_current_team_id(&state).await?;
    let server = server(&state, &team_id, &server_id).await?;
    let (_run_guard, _cancel) =
        super::provisioning::ProvisioningGuard::register(&state.provisioning, &server_id)?;
    let sites = sites(&state)?;
    let (site, update) = sites
        .request_removal(&team_id, &server_id, &site_id)
        .await?;
    // The removal proceeds when no peer can fetch the team blob, and reports it once done.
    let requested = broadcast_and_notify(&state, &team_id, Some(update)).await;
    if !site.removed {
        match site.environment {
            DeploymentEnvironment::Production => {
                service::remove(&state.db, &server, &site_id).await?;
            }
            DeploymentEnvironment::Preview => {
                service::remove_previews(&state.db, &server, &site_id).await?;
            }
        }
        if let (true, Some(tunnel)) = (site.configuration.tunneled, &server.tunnel) {
            let servers = ServerService::new(service_with_key(&state)?);
            let creds = servers
                .cloudflare_creds_for_tunnel(&team_id, &server_id)
                .await?;
            let others = servers
                .tunneled_site_hostnames(&team_id, &server_id)
                .await?;
            cloudflare::unroute_site(&creds, tunnel, &site.configuration.domain, &others).await?;
        }
        let update = sites.finish_removal(&team_id, &server_id, &site_id).await?;
        return requested.and(broadcast_and_notify(&state, &team_id, Some(update)).await);
    }
    requested
}

#[tauri::command]
#[specta::specta]
pub async fn generate_site_workflow(
    server_id: String,
    site_id: String,
    state: State<'_, AppState>,
) -> Result<String> {
    let team_id = require_current_team_id(&state).await?;
    let site = sites(&state)?
        .get_active(&team_id, &server_id, &site_id)
        .await?;
    let site_request = site.request();
    Ok(match site.environment {
        DeploymentEnvironment::Production => workflow::render(&site_request)?,
        DeploymentEnvironment::Preview => workflow::render_preview(&site_request)?,
    })
}

#[tauri::command]
#[specta::specta]
pub async fn configure_site_deployment_key(
    server_id: String,
    site_id: String,
    public_key: String,
    state: State<'_, AppState>,
) -> Result<()> {
    let team_id = require_current_team_id(&state).await?;
    let site = sites(&state)?
        .get_active(&team_id, &server_id, &site_id)
        .await?;
    let server = server(&state, &team_id, &server_id).await?;
    let (_run_guard, _cancel) =
        super::provisioning::ProvisioningGuard::register(&state.provisioning, &server_id)?;
    match site.environment {
        DeploymentEnvironment::Production => {
            service::configure_key(&state.db, &server, &site_id, &public_key).await?
        }
        DeploymentEnvironment::Preview => {
            service::configure_preview_key(&state.db, &server, &site.request(), &public_key).await?
        }
    }
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn export_site_workflow(
    app: tauri::AppHandle,
    server_id: String,
    site_id: String,
    state: State<'_, AppState>,
) -> Result<Option<String>> {
    let team_id = require_current_team_id(&state).await?;
    let name = match sites(&state)?
        .get_active(&team_id, &server_id, &site_id)
        .await?
        .environment
    {
        DeploymentEnvironment::Production => "fadogen-deploy.yml",
        DeploymentEnvironment::Preview => "fadogen-preview.yml",
    };
    let content = generate_site_workflow(server_id, site_id, state).await?;
    super::save_text_file(app, "GitHub Actions", "yml", name, content).await
}

/// Internal preparation only; ordinary deployments still require a stateless image.
#[tauri::command]
#[specta::specta]
pub async fn generate_site_app_secret(
    server_id: String,
    site_id: String,
    state: State<'_, AppState>,
) -> Result<String> {
    let team = require_current_team_id(&state).await?;
    let (id, update) = SiteSecretService::new(service_with_key(&state)?)
        .generate_app_secret(&team, &server_id, &site_id)
        .await?;
    broadcast_and_notify(&state, &team, Some(update)).await?;
    Ok(id)
}

#[tauri::command]
#[specta::specta]
pub async fn get_site_app_secret_status(
    server_id: String,
    site_id: String,
    state: State<'_, AppState>,
) -> Result<SecretStatus> {
    let team = require_current_team_id(&state).await?;
    Ok(SiteSecretService::new(service_with_key(&state)?)
        .get_status(&team, &server_id, &site_id)
        .await?)
}

#[tauri::command]
#[specta::specta]
pub async fn publish_site_app_secret(
    server_id: String,
    site_id: String,
    state: State<'_, AppState>,
) -> Result<String> {
    let team = require_current_team_id(&state).await?;
    let server = server(&state, &team, &server_id).await?;
    let (_run_guard, _cancel) =
        super::provisioning::ProvisioningGuard::register(&state.provisioning, &server_id)?;
    // The lease keeps incident declarations out until the remote call ends.
    let (publication, _lease) = SiteSecretService::new(service_with_key(&state)?)
        .publication(&team, &server_id, &site_id)
        .await?;
    Ok(remote::publish(&state.db, &server, &publication).await?)
}

#[tauri::command]
#[specta::specta]
pub async fn declare_site_secret_incident(
    scope: IncidentScope,
    kind: IncidentKind,
    state: State<'_, AppState>,
) -> Result<()> {
    let team = require_current_team_id(&state).await?;
    let update = SiteSecretService::new(service_with_key(&state)?)
        .declare_incident(&team, scope, kind)
        .await?;
    // Recorded here, where it blocks publication, even when no peer can fetch it.
    broadcast_and_notify(&state, &team, Some(update)).await
}
