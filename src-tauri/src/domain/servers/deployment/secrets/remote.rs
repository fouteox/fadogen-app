//! SSH publication adapter; values travel on stdin, never in argv or files.
use super::SecretPublication;
use crate::domain::servers::{
    deployment::service,
    error::{Result, ServerError},
    provisioning::shell_quote,
};
use crate::domain::teams::model::Server;
use crate::infra::ssh::SshClient;
use sqlx::SqlitePool;

pub async fn publish(
    pool: &SqlitePool,
    server: &Server,
    publication: &SecretPublication,
) -> Result<String> {
    let ssh = service::connect(pool, server).await?;
    publish_over_ssh(&ssh, publication).await
}

pub(super) async fn publish_over_ssh(
    ssh: &SshClient,
    publication: &SecretPublication,
) -> Result<String> {
    // Each invocation carries its own runtime, avoiding replacement under an
    // already authenticated concurrent publisher. These files contain code only.
    let runtime =
        serde_json::to_string(include_str!("../runtime.py")).map_err(|_| publication_error())?;
    let script = format!(
        "import sys, types\nruntime = types.ModuleType('fadogen_deployment_runtime')\nexec({runtime}, runtime.__dict__)\nsys.modules[runtime.__name__] = runtime\n{}",
        include_str!("../secret_publish.py")
    );
    let ready = ssh
        .exec("test -d .local/bin && test -d .config/fadogen")
        .await?;
    if !ready.success() {
        return Err(publication_error());
    }
    let path = format!(
        ".local/bin/fadogen-secret-publish-{}.py",
        uuid::Uuid::new_v4()
    );
    ssh.upload(&path, script.as_bytes()).await?;
    let input = serde_json::to_vec(publication).map_err(|_| publication_error())?;
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(420),
        ssh.exec_with_stdin(&format!("python3 {}", shell_quote(&path)), &input),
    )
    .await;
    let _ = ssh.exec(&format!("rm -f {}", shell_quote(&path))).await;
    let output = result.map_err(|_| publication_error())??;
    let expected = format!(
        "fadogen-{}-app-secret-{}",
        publication.site_id, publication.id
    );
    // Never forward remote diagnostics: inspect --showsecret can contain values.
    if !output.success() || output.stdout.trim() != expected {
        return Err(publication_error());
    }
    Ok(expected)
}

fn publication_error() -> ServerError {
    ServerError::Validation(
        "Site secret publication failed; existing secrets were preserved".into(),
    )
}
