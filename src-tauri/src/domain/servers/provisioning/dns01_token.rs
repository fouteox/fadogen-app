//! Deposits a dedicated DNS-01 token on a provisioned server, in the production
//! Caddy's configuration directory, where a TLS policy names it by `{file.*}`
//! (ADR 0021). The proxy is never recreated: the playbook forces a reload of
//! its current configuration so the modules read the file again.

use std::collections::BTreeMap;

use sqlx::SqlitePool;
use tokio_util::sync::CancellationToken;

use super::model::ProvisioningEvent;
use super::post_provision::{self, SecretFile};
use super::service::{MANAGED_USER, require_acme_email};
use crate::domain::dns01::provider::Dns01Provider;
use crate::domain::servers::error::{Result, ServerError};
use crate::domain::teams::model::Server;

pub const DNS01_TOKEN_PLAYBOOK: &str = "playbooks/configure-dns01-token.yml";

/// Extra-var set to the absolute path of the token's private run file.
const TOKEN_FILE_VAR: &str = "fadogen_dns01_token_file";

/// The playbook's variables and the private file carrying `token`, refused
/// when the provider's module would refuse it. The error never quotes it.
fn token_run(
    provider: Dns01Provider,
    token: &str,
) -> Result<(BTreeMap<String, String>, Vec<SecretFile>)> {
    if !provider.accepts_token(token) {
        return Err(ServerError::InvalidInput(format!(
            "The token is not a {} API token",
            provider.caddy_module()
        )));
    }
    let vars = BTreeMap::from([
        ("fadogen_target_user".to_string(), MANAGED_USER.to_string()),
        (
            "fadogen_dns01_token_name".to_string(),
            provider.token_file_name(),
        ),
    ]);
    let secret = SecretFile {
        relative_path: "dns01.token".to_string(),
        contents: token.to_string(),
        var_name: TOKEN_FILE_VAR.to_string(),
    };
    Ok((vars, vec![secret]))
}

/// Refuses a server the production proxy cannot serve: one not provisioned
/// yet, or one behind a Cloudflare tunnel, whose edge terminates TLS.
fn require_proxy_server(server: &Server) -> Result<()> {
    if server.managed_username.as_deref() != Some(MANAGED_USER) {
        return Err(ServerError::InvalidInput(
            "Server is not provisioned yet. Provision it first".to_string(),
        ));
    }
    if server.tunnel.is_some() {
        return Err(ServerError::InvalidInput(
            "A tunneled server gets its certificates from Cloudflare's edge".to_string(),
        ));
    }
    Ok(())
}

/// Deposits `token` for `provider` on `server` and forces the production
/// proxy, when running, to reload so its modules read the file again.
/// Depositing again replaces the file.
pub async fn deposit_token<F>(
    pool: &SqlitePool,
    server: &Server,
    provider: Dns01Provider,
    token: &str,
    acme_email: Option<&str>,
    cancel: &CancellationToken,
    on_event: &mut F,
) -> Result<()>
where
    F: FnMut(ProvisioningEvent),
{
    require_proxy_server(server)?;
    require_acme_email(acme_email)?;
    let (vars, secrets) = token_run(provider, token)?;
    post_provision::run_playbooks_as_admin(
        pool,
        server,
        &[DNS01_TOKEN_PLAYBOOK],
        &vars,
        &secrets,
        cancel,
        on_event,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::dns01::provider::Dns01Provider;
    use crate::domain::servers::provisioning::post_provision::{service_command, stage_run};

    const TOKEN: &str = "sentinelTokenValue0123456789abcdefghijKL";
    const ROOT: &str = "/home/admin/.fadogen/runs/id";

    #[test]
    fn the_token_leaves_only_in_its_private_file() {
        let (vars, secrets) = token_run(Dns01Provider::Cloudflare, TOKEN).unwrap();
        let staged = stage_run(ROOT, "id", &[DNS01_TOKEN_PLAYBOOK], &vars, &secrets).unwrap();

        let carriers: Vec<_> = staged
            .private_files
            .iter()
            .filter(|(_, contents)| String::from_utf8_lossy(contents).contains(TOKEN))
            .map(|(path, _)| path.as_str())
            .collect();
        assert_eq!(carriers, [format!("{ROOT}/dns01.token")]);
        let vars_file = staged
            .private_files
            .iter()
            .find(|(path, _)| path.ends_with(".fadogen-vars.json"))
            .expect("the extra-vars file is staged");
        let extra_vars: std::collections::BTreeMap<String, String> =
            serde_json::from_slice(&vars_file.1).unwrap();
        assert_eq!(
            extra_vars[TOKEN_FILE_VAR],
            format!("{ROOT}/dns01.token"),
            "the extra-var carries the absolute path, never the value"
        );
        assert!(!staged.script.contains(TOKEN), "the playbook argv");
        let argv = service_command("/home/admin", ROOT, "fadogen-admin-id.service");
        assert!(!argv.contains(TOKEN));
    }

    #[test]
    fn the_playbook_learns_the_file_name_of_the_provider() {
        let (vars, _) = token_run(Dns01Provider::Cloudflare, TOKEN).unwrap();
        assert_eq!(vars["fadogen_dns01_token_name"], "cloudflare.token");
        assert_eq!(vars["fadogen_target_user"], "deploy");
    }

    #[test]
    fn only_a_provisioned_server_reached_directly_takes_a_token() {
        let mut server: Server = serde_json::from_value(serde_json::json!({
            "id": "srv", "name": "srv", "ip": "203.0.113.1", "status": "ready",
            "managedUsername": "deploy", "createdAt": "2026-09-26T00:00:00Z"
        }))
        .unwrap();
        assert!(require_proxy_server(&server).is_ok());
        server.managed_username = None;
        assert!(require_proxy_server(&server).is_err(), "not provisioned");
        server.managed_username = Some(MANAGED_USER.to_string());
        server.tunnel = serde_json::from_value(serde_json::json!({
            "integrationId": "int", "zoneId": "z", "zoneName": "example.com",
            "sshSubdomain": "ssh"
        }))
        .unwrap();
        assert!(require_proxy_server(&server).is_err(), "tunneled");
    }

    #[test]
    fn a_token_the_module_would_refuse_never_leaves_nor_shows_in_the_error() {
        let token = format!("{TOKEN} ");
        let error = token_run(Dns01Provider::Cloudflare, &token).err().unwrap();
        assert!(matches!(error, ServerError::InvalidInput(_)));
        assert!(!error.to_string().contains(TOKEN));
    }
}
