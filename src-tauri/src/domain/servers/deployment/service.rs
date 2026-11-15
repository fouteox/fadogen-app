//! SSH orchestration reuses the provisioner's pinned transport and admin runner.

use super::{SiteDeployment, SiteRequest};
use crate::domain::servers::{
    error::{Result, ServerError},
    provisioning::post_provision,
};
use crate::domain::teams::model::Server;
use crate::infra::ssh::SshClient;
use crate::shared::shell::shell_quote;
use sqlx::SqlitePool;
use std::collections::BTreeMap;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

fn supported(server: &Server) -> Result<()> {
    if server.managed_username.as_deref() != Some("deploy") || server.tunnel.is_some() {
        return Err(ServerError::InvalidInput("This first deployment path requires a provisioned, directly reachable server; tunneled sites are not supported yet".into()));
    }
    Ok(())
}

pub async fn prepare_proxy(
    pool: &SqlitePool,
    server: &Server,
    image: &str,
    cancel: &CancellationToken,
) -> Result<()> {
    supported(server)?;
    let valid_image = image
        .strip_prefix("ghcr.io/")
        .and_then(|s| s.split_once("/fadogen-caddy:sha-"))
        .is_some_and(|(owner, sha)| {
            !owner.is_empty()
                && owner
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
                && sha.len() == 40
                && sha
                    .chars()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        });
    if !valid_image {
        return Err(ServerError::InvalidInput(
            "Provide the published Fadogen Caddy image ghcr.io/owner/fadogen-caddy:sha-<full commit SHA>"
                .into(),
        ));
    }
    let vars = BTreeMap::from([
        ("fadogen_target_user".into(), "deploy".into()),
        ("fadogen_caddy_image".into(), image.into()),
    ]);
    post_provision::run_playbooks_as_admin(
        pool,
        server,
        &["playbooks/configure-production-proxy.yml"],
        &vars,
        &[],
        cancel,
        &mut |_| {},
    )
    .await
}

pub(super) async fn connect(pool: &SqlitePool, server: &Server) -> Result<SshClient> {
    supported(server)?;
    let private = server
        .managed_private_key
        .as_deref()
        .ok_or_else(|| ServerError::Validation("Missing deploy key".into()))?;
    post_provision::connect_as(pool, server, "deploy", private).await
}

async fn checked(ssh: &SshClient, command: &str) -> Result<String> {
    let result = ssh.exec(command).await?;
    if !result.success() {
        return Err(ServerError::Validation(result.stderr.trim().to_string()));
    }
    Ok(result.stdout)
}

async fn run_script(ssh: &SshClient, arguments: &[&str]) -> Result<String> {
    checked(ssh, "mkdir -p .local/bin").await?;
    let script = format!(".local/bin/fadogen-site-deploy-{}", Uuid::new_v4());
    ssh.upload(&script, include_bytes!("runtime.py")).await?;
    let args = arguments
        .iter()
        .map(|arg| shell_quote(arg))
        .collect::<Vec<_>>()
        .join(" ");
    let result = checked(ssh, &format!("python3 {} {args}", shell_quote(&script))).await;
    let _ = ssh.exec(&format!("rm -f {}", shell_quote(&script))).await;
    result
}

pub async fn deploy(
    pool: &SqlitePool,
    server: &Server,
    site: &SiteRequest,
    image: &str,
) -> Result<SiteDeployment> {
    deploy_configuration(pool, server, &site.id, &site.configuration()?, image).await
}

/// Registers `configuration` as the site's, then deploys `image`. The
/// qualification changes only the ACME issuer of a rendered configuration.
pub(super) async fn deploy_configuration(
    pool: &SqlitePool,
    server: &Server,
    site_id: &str,
    configuration: &str,
    image: &str,
) -> Result<SiteDeployment> {
    let ssh = connect(pool, server).await?;
    checked(&ssh, "test -x .local/bin/fadogen-caddy-render && test -S .config/fadogen/caddy/admin.sock || { echo 'Prepare the production proxy with a published Fadogen Caddy image first' >&2; exit 1; }").await?;
    checked(
        &ssh,
        "mkdir -p .config/fadogen/sites && chmod 700 .config/fadogen .config/fadogen/sites",
    )
    .await?;
    let staged = format!(".config/fadogen/sites/.pending-{}.json", Uuid::new_v4());
    ssh.upload(&staged, configuration.as_bytes()).await?;
    let result = run_script(&ssh, &[site_id, image, &staged]).await;
    let _ = ssh.exec(&format!("rm -f {}", shell_quote(&staged))).await;
    parse(&result?)
}

pub async fn rollback(pool: &SqlitePool, server: &Server, site_id: &str) -> Result<SiteDeployment> {
    let ssh = connect(pool, server).await?;
    parse(&run_script(&ssh, &[site_id, "rollback"]).await?)
}

pub async fn remove(pool: &SqlitePool, server: &Server, site_id: &str) -> Result<()> {
    let ssh = connect(pool, server).await?;
    run_script(&ssh, &[site_id, "remove"]).await?;
    Ok(())
}

fn parse(output: &str) -> Result<SiteDeployment> {
    serde_json::from_str(output.trim())
        .map_err(|e| ServerError::Validation(format!("Invalid deployment status: {e}")))
}

pub async fn list(pool: &SqlitePool, server: &Server) -> Result<Vec<SiteDeployment>> {
    let ssh = connect(pool, server).await?;
    serde_json::from_str(run_script(&ssh, &["list"]).await?.trim())
        .map_err(|e| ServerError::Validation(format!("Invalid site status: {e}")))
}

pub async fn configure_key(
    pool: &SqlitePool,
    server: &Server,
    site_id: &str,
    public_key: &str,
) -> Result<()> {
    if site_id.is_empty()
        || site_id.len() > 48
        || !site_id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    {
        return Err(ServerError::InvalidInput("Invalid site identifier".into()));
    }
    let public_key = public_key.trim();
    if public_key.chars().any(char::is_control) {
        return Err(ServerError::InvalidInput("Invalid SSH public key".into()));
    }
    let key = russh::keys::PublicKey::from_openssh(public_key)
        .and_then(|key| key.to_openssh())
        .map_err(|_| ServerError::InvalidInput("Invalid SSH public key".into()))?;
    if !key.starts_with("ssh-ed25519 ") {
        return Err(ServerError::InvalidInput(
            "Use a dedicated Ed25519 deployment key".into(),
        ));
    }
    let ssh = connect(pool, server).await?;
    checked(
        &ssh,
        &format!(
            "test -f {}",
            shell_quote(&format!(".config/fadogen/sites/{site_id}.json"))
        ),
    )
    .await?;
    let staged = format!(".local/bin/.fadogen-site-deploy-{}", Uuid::new_v4());
    ssh.upload(&staged, include_bytes!("runtime.py")).await?;
    let marker = format!("fadogen-site:{site_id}");
    let line = format!(
        "restrict,command=\"/usr/bin/flock -w 300 /home/deploy/.config/fadogen/deployment.lock python3 /home/deploy/.local/bin/fadogen-site-deploy --locked {site_id}\" {key} {marker}"
    );
    let program = include_str!("key_install.py");
    let result = checked(
        &ssh,
        &format!(
            "python3 -c {} {} {} {}",
            shell_quote(program),
            shell_quote(&marker),
            shell_quote(&line),
            shell_quote(&staged)
        ),
    )
    .await;
    let _ = ssh.exec(&format!("rm -f {}", shell_quote(&staged))).await;
    result?;
    Ok(())
}
