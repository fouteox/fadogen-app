//! SSH orchestration reuses the provisioner's pinned transport and admin runner.

use super::{SiteDeployment, SiteRequest};
use crate::domain::servers::{
    error::{Result, ServerError},
    provisioning::{post_provision, transfer},
};
use crate::domain::teams::model::Server;
use crate::infra::ssh::SshClient;
use crate::shared::shell::Script;
use sqlx::SqlitePool;
use std::collections::BTreeMap;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

fn supported(server: &Server) -> Result<()> {
    if server.managed_username.as_deref() != Some("deploy") {
        return Err(ServerError::InvalidInput(
            "This deployment path requires a provisioned server".into(),
        ));
    }
    Ok(())
}

/// The variables of `configure-production-proxy.yml`.
fn proxy_vars(server: &Server, image: &str) -> BTreeMap<String, String> {
    let mut vars = post_provision::firewall_vars(server.sshd_port, server.tunnel.is_some());
    vars.insert("fadogen_target_user".into(), "deploy".into());
    vars.insert("fadogen_caddy_image".into(), image.into());
    vars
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
    let vars = proxy_vars(server, image);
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

async fn checked(ssh: &SshClient, script: &Script) -> Result<String> {
    let result = ssh.exec(script).await?;
    if !result.success() {
        return Err(ServerError::Validation(result.stderr.trim().to_string()));
    }
    Ok(result.stdout)
}

/// Uploads the runtime under a name of its own, runs it with `arguments`
/// and removes it, whatever the outcome.
async fn run_script(ssh: &SshClient, arguments: &[&str]) -> Result<String> {
    let runtime = format!(".local/bin/fadogen-site-deploy-{}", Uuid::new_v4());
    let run = runtime_script(&runtime, arguments)?;
    let remove = transfer::remove_file(&runtime)?;
    checked(ssh, &Script::from_code("mkdir -p .local/bin")).await?;
    ssh.upload(&runtime, include_bytes!("runtime.py")).await?;
    let result = checked(ssh, &run).await;
    let _ = ssh.exec(&remove).await;
    result
}

/// Runs the runtime uploaded at `runtime` with `arguments`.
fn runtime_script(runtime: &str, arguments: &[&str]) -> Result<Script> {
    let mut script = Script::new();
    script.var("RUNTIME", runtime)?;
    for argument in arguments {
        script.arg(argument)?;
    }
    script.line("python3 \"$RUNTIME\" \"$@\"");
    Ok(script)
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
    require_proxy(&ssh).await?;
    let staged = format!(".config/fadogen/sites/.pending-{}.json", Uuid::new_v4());
    let remove = transfer::remove_file(&staged)?;
    ssh.upload(&staged, configuration.as_bytes()).await?;
    let result = run_script(&ssh, &[site_id, image, &staged]).await;
    let _ = ssh.exec(&remove).await;
    parse(&result?)
}

/// The site registrations live in directories only `deploy` reads, which
/// exist once the production proxy is ready.
async fn require_proxy(ssh: &SshClient) -> Result<()> {
    checked(ssh, &Script::from_code("test -x .local/bin/fadogen-caddy-render && test -S .config/fadogen/caddy/admin.sock || { echo 'Prepare the production proxy with a published Fadogen Caddy image first' >&2; exit 1; }")).await?;
    checked(
        ssh,
        &Script::from_code(
            "mkdir -p .config/fadogen/sites .config/fadogen/previews && chmod 700 .config/fadogen .config/fadogen/sites .config/fadogen/previews",
        ),
    )
    .await?;
    Ok(())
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

/// What a deployment key reaches: one site, or the previews a preview
/// environment derives from its template.
#[derive(Clone, Copy)]
enum KeyScope {
    Site,
    Preview,
}

/// Installs `key` as the site's bounded deployment key, and the runtime
/// staged at `staged` as the one its forced command runs.
///
/// The `authorized_keys` line is a value here, but sshd later hands its
/// forced command to the login shell of `deploy`, which reads it as code.
/// Its only part that varies is `site_id`, which the caller restricts to
/// `[a-z0-9-]`, and `key_install.py` refuses any line whose forced command
/// is not exactly this one, so that shell only ever reads constant words.
fn key_install_script(scope: KeyScope, site_id: &str, key: &str, staged: &str) -> Result<Script> {
    let (marker, command) = match scope {
        KeyScope::Site => (format!("fadogen-site:{site_id}"), site_id.to_owned()),
        KeyScope::Preview => (
            format!("fadogen-preview:{site_id}"),
            format!("--preview {site_id}"),
        ),
    };
    let line = format!(
        "restrict,command=\"/usr/bin/flock -w 300 /home/deploy/.config/fadogen/deployment.lock python3 /home/deploy/.local/bin/fadogen-site-deploy --locked {command}\" {key} {marker}"
    );
    let mut script = Script::new();
    script.var("PROGRAM", include_str!("key_install.py"))?;
    script.arg(&marker)?.arg(&line)?.arg(staged)?;
    script.line("python3 -c \"$PROGRAM\" \"$@\"");
    Ok(script)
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

fn validate_site_id(site_id: &str) -> Result<()> {
    if site_id.is_empty()
        || site_id.len() > 48
        || !site_id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    {
        return Err(ServerError::InvalidInput("Invalid site identifier".into()));
    }
    Ok(())
}

/// The OpenSSH form of a dedicated Ed25519 deployment key.
fn deployment_key(public_key: &str) -> Result<String> {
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
    Ok(key)
}

/// Installs `key` once the site or environment it reaches is registered.
async fn install_key(ssh: &SshClient, scope: KeyScope, site_id: &str, key: &str) -> Result<()> {
    let staged = format!(".local/bin/.fadogen-site-deploy-{}", Uuid::new_v4());
    let install = key_install_script(scope, site_id, key, &staged)?;
    let remove = transfer::remove_file(&staged)?;
    let mut registered = Script::new();
    registered.var("SITE_ID", site_id)?;
    registered.line(match scope {
        KeyScope::Site => "test -f \".config/fadogen/sites/$SITE_ID.json\"",
        KeyScope::Preview => "test -f \".config/fadogen/previews/$SITE_ID.json\"",
    });
    checked(ssh, &registered).await?;
    ssh.upload(&staged, include_bytes!("runtime.py")).await?;
    let result = checked(ssh, &install).await;
    let _ = ssh.exec(&remove).await;
    result?;
    Ok(())
}

pub async fn configure_key(
    pool: &SqlitePool,
    server: &Server,
    site_id: &str,
    public_key: &str,
) -> Result<()> {
    validate_site_id(site_id)?;
    let key = deployment_key(public_key)?;
    let ssh = connect(pool, server).await?;
    install_key(&ssh, KeyScope::Site, site_id, &key).await
}

/// Registers the preview environment's template on the server, then installs
/// `public_key` as the key its workflow derives and removes previews with.
pub async fn configure_preview_key(
    pool: &SqlitePool,
    server: &Server,
    site: &SiteRequest,
    public_key: &str,
) -> Result<()> {
    validate_site_id(&site.id)?;
    let key = deployment_key(public_key)?;
    let template = site.preview_configuration()?;
    let ssh = connect(pool, server).await?;
    require_proxy(&ssh).await?;
    let staged = format!(".config/fadogen/previews/.pending-{}.json", Uuid::new_v4());
    let remove = transfer::remove_file(&staged)?;
    ssh.upload(&staged, template.as_bytes()).await?;
    let result = run_script(&ssh, &["--preview", &site.id, "register", &staged]).await;
    let _ = ssh.exec(&remove).await;
    result?;
    install_key(&ssh, KeyScope::Preview, &site.id, &key).await
}

/// Removes a preview environment: its key, every preview and its template.
pub async fn remove_previews(pool: &SqlitePool, server: &Server, site_id: &str) -> Result<()> {
    validate_site_id(site_id)?;
    let ssh = connect(pool, server).await?;
    run_script(&ssh, &["--preview", site_id, "remove"]).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn preparing_the_proxy_keeps_the_ssh_access_the_firewall_role_renders() {
        let mut server: Server = serde_json::from_value(json!({
            "id": "srv", "name": "srv", "ip": "203.0.113.1", "status": "ready",
            "sshdPort": 2222, "createdAt": "2026-09-26T00:00:00Z"
        }))
        .unwrap();
        let vars = proxy_vars(&server, "image");
        assert_eq!(
            vars.get("fadogen_sshd_port").map(String::as_str),
            Some("2222")
        );
        assert_eq!(vars["has_cloudflare_tunnel"], "false");

        server.tunnel = serde_json::from_value(json!({
            "integrationId": "int", "zoneId": "z", "zoneName": "example.com",
            "sshSubdomain": "ssh"
        }))
        .unwrap();
        assert_eq!(
            proxy_vars(&server, "image")["has_cloudflare_tunnel"],
            "true"
        );
    }
}
