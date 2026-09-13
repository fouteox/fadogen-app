//! Application boundary for shared, stateless production deployments.
use crate::commands::teams::{
    broadcast_and_notify, notify_blob_changed, require_current_team_id, service_with_key,
};
use crate::domain::projects::service::ProjectService;
use crate::domain::servers::{
    deployment::{
        SiteDeployment, SiteRequest,
        secrets::{IncidentKind, IncidentScope, SecretStatus, SiteSecretService, remote},
        service,
        shared::{DeploymentSite, DeploymentSiteService},
    },
    error::ServerError,
    service::ServerService,
};
use crate::domain::teams::model::{Server, TeamRole};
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

fn sites(state: &AppState) -> Result<DeploymentSiteService> {
    Ok(DeploymentSiteService::new(service_with_key(state)?))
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

#[tauri::command]
#[specta::specta]
pub async fn link_http_site(
    server_id: String,
    site: SiteRequest,
    state: State<'_, AppState>,
) -> Result<DeploymentSite> {
    let team_id = require_current_team_id(&state).await?;
    server(&state, &team_id, &server_id).await?;
    let project = ProjectService::new(state.db.clone())
        .get_project(&site.project_id)
        .await?;
    let (site, update) = sites(&state)?
        .link(&team_id, &server_id, site, project.name)
        .await?;
    broadcast_and_notify(&state, &team_id, Some(update)).await;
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
    let site = sites(&state)?
        .get_active(&team_id, &server_id, &site_id)
        .await?;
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
    sites(&state)?
        .get_active(&team_id, &server_id, &site_id)
        .await?;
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
    broadcast_and_notify(&state, &team_id, Some(update)).await;
    if !site.removed {
        service::remove(&state.db, &server, &site_id).await?;
        let update = sites.finish_removal(&team_id, &server_id, &site_id).await?;
        broadcast_and_notify(&state, &team_id, Some(update)).await;
    }
    Ok(())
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
    Ok(crate::domain::servers::deployment::workflow::render(
        &site.request(),
    )?)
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
    sites(&state)?
        .get_active(&team_id, &server_id, &site_id)
        .await?;
    let server = server(&state, &team_id, &server_id).await?;
    let (_run_guard, _cancel) =
        super::provisioning::ProvisioningGuard::register(&state.provisioning, &server_id)?;
    Ok(service::configure_key(&state.db, &server, &site_id, &public_key).await?)
}

#[tauri::command]
#[specta::specta]
pub async fn export_site_workflow(
    app: tauri::AppHandle,
    server_id: String,
    site_id: String,
    state: State<'_, AppState>,
) -> Result<Option<String>> {
    let content = generate_site_workflow(server_id, site_id, state).await?;
    super::save_text_file(app, "GitHub Actions", "yml", "fadogen-deploy.yml", content).await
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
    broadcast_and_notify(&state, &team, Some(update)).await;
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
    let declaration = SiteSecretService::new(service_with_key(&state)?)
        .declare_incident(&team, scope, kind)
        .await?;
    if !declaration.reaches_peers {
        // Recorded here, where it blocks publication, but too large for peers to fetch.
        notify_blob_changed(&state, &team);
        return Err(ServerError::InvalidInput(
            "The incident is recorded on this device, but the team data is too large to synchronize it with other devices".into(),
        )
        .into());
    }
    broadcast_and_notify(&state, &team, Some(declaration.update)).await;
    Ok(())
}
