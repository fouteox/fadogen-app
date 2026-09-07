//! SSH orchestration reuses the provisioner's pinned transport and admin runner.

use super::{SiteDeployment, SiteRequest};
use crate::domain::servers::{
    error::{Result, ServerError},
    provisioning::{post_provision, shell_quote},
};
use crate::domain::teams::model::Server;
use crate::infra::ssh::SshClient;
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

pub async fn prepare_proxy(pool: &SqlitePool, server: &Server, image: &str) -> Result<()> {
    supported(server)?;
    let valid_image = image
        .strip_prefix("ghcr.io/")
        .and_then(|s| s.split_once("/spin-caddy:sha-"))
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
            "Provide the published Spin Caddy image ghcr.io/owner/spin-caddy:sha-<full commit SHA>"
                .into(),
        ));
    }
    let vars = BTreeMap::from([
        ("fadogen_target_user".into(), "deploy".into()),
        ("spin_caddy_image".into(), image.into()),
    ]);
    post_provision::run_playbooks_as_admin(
        pool,
        server,
        &["playbooks/configure-production-proxy.yml"],
        &vars,
        &[],
        &CancellationToken::new(),
        &mut |_| {},
    )
    .await
}

async fn connect(pool: &SqlitePool, server: &Server) -> Result<SshClient> {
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
    let script = format!(".local/bin/spin-site-deploy-{}", Uuid::new_v4());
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
    let configuration = site.configuration()?;
    let ssh = connect(pool, server).await?;
    checked(&ssh, "test -x .local/bin/spin-caddy-render && test -S .config/spin/caddy/admin.sock || { echo 'Prepare the production proxy with a published Spin Caddy image first' >&2; exit 1; }").await?;
    checked(
        &ssh,
        "mkdir -p .config/spin/sites && chmod 700 .config/spin .config/spin/sites",
    )
    .await?;
    let staged = format!(".config/spin/sites/.pending-{}.json", Uuid::new_v4());
    ssh.upload(&staged, configuration.as_bytes()).await?;
    let result = run_script(&ssh, &[&site.id, image, &staged]).await;
    let _ = ssh.exec(&format!("rm -f {}", shell_quote(&staged))).await;
    parse(&result?)
}

pub async fn rollback(pool: &SqlitePool, server: &Server, site_id: &str) -> Result<SiteDeployment> {
    let ssh = connect(pool, server).await?;
    parse(&run_script(&ssh, &[site_id, "rollback"]).await?)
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
            shell_quote(&format!(".config/spin/sites/{site_id}.json"))
        ),
    )
    .await?;
    let staged = format!(".local/bin/.spin-site-deploy-{}", Uuid::new_v4());
    ssh.upload(&staged, include_bytes!("runtime.py")).await?;
    checked(
        &ssh,
        &format!(
            "chmod 700 {} && mv {} .local/bin/spin-site-deploy",
            shell_quote(&staged),
            shell_quote(&staged)
        ),
    )
    .await?;
    let marker = format!("spin-site:{site_id}");
    let line = format!(
        "restrict,command=\"python3 /home/deploy/.local/bin/spin-site-deploy {site_id}\" {key} {marker}"
    );
    let program = r#"import fcntl,os,pathlib,tempfile,sys
home=pathlib.Path.home()
with (home/'.config/spin/deployment.lock').open('a') as lock:
 fcntl.flock(lock,fcntl.LOCK_EX|fcntl.LOCK_NB)
 directory=home/'.ssh'
 directory.mkdir(mode=0o700,exist_ok=True)
 path=directory/'authorized_keys'
 lines=path.read_text().splitlines() if path.exists() else []
 lines=[line for line in lines if not line.endswith(' '+sys.argv[1])]
 lines.append(sys.argv[2])
 fd,temporary=tempfile.mkstemp(dir=directory)
 with os.fdopen(fd,'w') as output:
  output.write('\n'.join(lines)+'\n')
  output.flush()
  os.fsync(output.fileno())
 os.replace(temporary,path)
"#;
    checked(
        &ssh,
        &format!(
            "python3 -c {} {} {}",
            shell_quote(program),
            shell_quote(&marker),
            shell_quote(&line)
        ),
    )
    .await?;
    Ok(())
}
