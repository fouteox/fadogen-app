//! Application boundary for the first supported production deployment path.
use crate::commands::teams::{require_current_team_id, service_with_key};
use crate::domain::projects::service::ProjectService;
use crate::domain::servers::{
    deployment::{SiteDeployment, SiteRequest, service},
    error::ServerError,
    service::ServerService,
};
use crate::domain::teams::model::{Server, TeamRole};
use crate::{AppState, error::Result};
use tauri::State;

async fn server(state: &AppState, id: &str) -> Result<Server> {
    let team_id = require_current_team_id(state).await?;
    let teams = service_with_key(state)?;
    if teams.get_team(&team_id).await?.role != TeamRole::Admin {
        return Err(ServerError::InvalidInput(
            "Only team administrators can manage deployed sites".into(),
        )
        .into());
    }
    Ok(ServerService::new(teams).get_server(&team_id, id).await?)
}

#[tauri::command]
#[specta::specta]
pub async fn prepare_production_proxy(
    server_id: String,
    image: String,
    state: State<'_, AppState>,
) -> Result<()> {
    let server = server(&state, &server_id).await?;
    let (_run_guard, cancel) =
        super::provisioning::ProvisioningGuard::register(&state.provisioning, &server_id)?;
    Ok(service::prepare_proxy(&state.db, &server, &image, &cancel).await?)
}

#[tauri::command]
#[specta::specta]
pub async fn deploy_http_site(
    server_id: String,
    site: SiteRequest,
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
    site.validate()?;
    ProjectService::new(state.db.clone())
        .get_project(&site.project_id)
        .await?;
    let server = server(&state, &server_id).await?;
    Ok(service::deploy(&state.db, &server, &site, &image).await?)
}

#[tauri::command]
#[specta::specta]
pub async fn rollback_http_site(
    server_id: String,
    site_id: String,
    state: State<'_, AppState>,
) -> Result<SiteDeployment> {
    let server = server(&state, &server_id).await?;
    Ok(service::rollback(&state.db, &server, &site_id).await?)
}

#[tauri::command]
#[specta::specta]
pub async fn list_http_sites(
    server_id: String,
    state: State<'_, AppState>,
) -> Result<Vec<SiteDeployment>> {
    let server = server(&state, &server_id).await?;
    Ok(service::list(&state.db, &server).await?)
}

#[tauri::command]
#[specta::specta]
pub async fn remove_http_site(
    server_id: String,
    site_id: String,
    state: State<'_, AppState>,
) -> Result<()> {
    let server = server(&state, &server_id).await?;
    let (_run_guard, _cancel) =
        super::provisioning::ProvisioningGuard::register(&state.provisioning, &server_id)?;
    Ok(service::remove(&state.db, &server, &site_id).await?)
}

#[tauri::command]
#[specta::specta]
pub async fn generate_site_workflow(site: SiteRequest) -> Result<String> {
    Ok(crate::domain::servers::deployment::workflow::render(&site)?)
}

#[tauri::command]
#[specta::specta]
pub async fn configure_site_deployment_key(
    server_id: String,
    site_id: String,
    public_key: String,
    state: State<'_, AppState>,
) -> Result<()> {
    let server = server(&state, &server_id).await?;
    let (_run_guard, _cancel) =
        super::provisioning::ProvisioningGuard::register(&state.provisioning, &server_id)?;
    Ok(service::configure_key(&state.db, &server, &site_id, &public_key).await?)
}

#[tauri::command]
#[specta::specta]
pub async fn export_site_workflow(
    app: tauri::AppHandle,
    site: SiteRequest,
) -> Result<Option<String>> {
    let content = crate::domain::servers::deployment::workflow::render(&site)?;
    super::save_text_file(app, "GitHub Actions", "yml", "spin-deploy.yml", content).await
}
