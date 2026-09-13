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
use std::time::Duration;

/// Bound on the publisher script itself.
const EXECUTION_TIMEOUT: Duration = Duration::from_secs(420);

/// Bound on removing the uploaded script, attempted whatever the outcome.
const CLEANUP_TIMEOUT: Duration = Duration::from_secs(10);

/// Bound on a whole publication, connection and cleanup included. The caller holds the
/// team's publication lease until [`publish`] returns, and incident declarations and
/// member removals on this device wait for that lease.
const PUBLICATION_DEADLINE: Duration = Duration::from_secs(480);

pub async fn publish(
    pool: &SqlitePool,
    server: &Server,
    publication: &SecretPublication,
) -> Result<String> {
    within(PUBLICATION_DEADLINE, async {
        let ssh = service::connect(pool, server).await?;
        publish_over_ssh(&ssh, publication).await
    })
    .await
}

/// Runs a publication under `deadline`, reporting an expired one as a failed publication.
async fn within<T>(
    deadline: Duration,
    publication: impl std::future::Future<Output = Result<T>>,
) -> Result<T> {
    tokio::time::timeout(deadline, publication)
        .await
        .map_err(|_| publication_error())?
}

pub(super) async fn publish_over_ssh(
    ssh: &SshClient,
    publication: &SecretPublication,
) -> Result<String> {
    // The key the server presents identifies the machine, whatever address or alias
    // reached it: nothing is published to a machine under a host compromise.
    if ssh
        .host_key_fingerprint()
        .is_some_and(|fingerprint| publication.compromised_hosts.contains(&fingerprint))
    {
        return Err(ServerError::Validation(
            "Site-secret integrity recovery is required before publication".into(),
        ));
    }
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
        EXECUTION_TIMEOUT,
        ssh.exec_with_stdin(&format!("python3 {}", shell_quote(&path)), &input),
    )
    .await;
    let _ = tokio::time::timeout(
        CLEANUP_TIMEOUT,
        ssh.exec(&format!("rm -f {}", shell_quote(&path))),
    )
    .await;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_publication_that_never_ends_fails_at_its_deadline() {
        let error = within(
            std::time::Duration::from_millis(50),
            std::future::pending::<Result<String>>(),
        )
        .await
        .unwrap_err();
        assert_eq!(error.to_string(), publication_error().to_string());
    }
}
