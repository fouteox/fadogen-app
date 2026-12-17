//! Opt-in qualification against a disposable VM's real OpenSSH, OCI registry and ACME CA.
use super::{service, shared::DeploymentSiteService, shared_tests};
use crate::domain::servers::provisioning::post_provision;
use crate::domain::teams::{model::Server, service::TeamService};
use crate::infra::{
    http::reqwest,
    ssh::{SshAuth, SshClient, SshConfig},
};
use serde::Deserialize;
use std::{path::PathBuf, time::Duration};
use tokio_util::sync::CancellationToken;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Fixture {
    host: String,
    port: u16,
    deploy_key: PathBuf,
    admin_key: PathBuf,
    ci_key: PathBuf,
    ci_public_key: PathBuf,
    host_public_key: String,
    root_certificate: PathBuf,
    proxy_image: String,
}

async fn checked(ssh: &SshClient, command: &str) -> String {
    let output = ssh.exec_raw(command).await.unwrap();
    assert!(
        output.success(),
        "Fixture command failed: {}",
        output.stderr
    );
    output.stdout.trim().to_string()
}

async fn request(
    client: &reqwest::Client,
    host: &str,
) -> std::result::Result<String, reqwest::Error> {
    client
        .get(format!("https://{host}/"))
        .send()
        .await?
        .error_for_status()?
        .text()
        .await
}

async fn wait_https(client: &reqwest::Client, host: &str) -> String {
    tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            if let Ok(body) = request(client, host).await {
                break body;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    })
    .await
    .expect("HTTPS issuance must complete")
}

mod deployment;
mod issuance;
mod provisioning;
mod proxy;
mod streams;
mod token;

impl Fixture {
    fn fingerprint(&self) -> String {
        russh::keys::PublicKey::from_openssh(&self.host_public_key)
            .unwrap()
            .fingerprint(Default::default())
            .to_string()
    }

    fn client(&self, root: &[u8], hosts: &[&str]) -> reqwest::Client {
        let root = reqwest::Certificate::from_pem(root).unwrap();
        let address: std::net::SocketAddr = format!("{}:443", self.host).parse().unwrap();
        let mut builder = reqwest::Client::builder()
            .no_proxy()
            .add_root_certificate(root);
        for host in hosts {
            builder = builder.resolve(host, address);
        }
        builder
            .pool_max_idle_per_host(0)
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap()
    }
}

struct Connected {
    fixture: Fixture,
    db: sqlx::SqlitePool,
    secret: String,
    team: String,
    server_id: String,
    server: Server,
    ssh: SshClient,
}

/// The fixture's server in a fresh team, its host key pinned, connected as deploy.
async fn connect_fixture() -> Connected {
    assert_eq!(
        std::env::var("FADOGEN_DISPOSABLE_DEPLOYMENT_TESTS").as_deref(),
        Ok("1")
    );
    let fixture: Fixture = serde_json::from_slice(
        &std::fs::read(std::env::var("FADOGEN_DEPLOYMENT_FIXTURE").unwrap()).unwrap(),
    )
    .unwrap();
    let (db, secret, team, server_id) = shared_tests::setup().await;
    let teams = TeamService::with_key(db.clone(), secret.clone());
    let mut server: Server = teams
        .get_team_payload(&team)
        .await
        .unwrap()
        .payload
        .servers
        .remove(0);
    server.ip.clone_from(&fixture.host);
    server.port = Some(fixture.port);
    server.managed_private_key = Some(std::fs::read_to_string(&fixture.deploy_key).unwrap());
    server.admin_private_key = Some(std::fs::read_to_string(&fixture.admin_key).unwrap());
    let fingerprint = fixture.fingerprint();
    sqlx::query(
        "INSERT INTO ssh_known_hosts (server_id, fingerprint, captured_at) VALUES (?, ?, ?)",
    )
    .bind(&server_id)
    .bind(&fingerprint)
    .bind(crate::infra::now_rfc3339())
    .execute(&db)
    .await
    .unwrap();
    let ssh = post_provision::connect_as(
        &db,
        &server,
        "deploy",
        server.managed_private_key.as_deref().unwrap(),
    )
    .await
    .unwrap();
    checked(&ssh, "test -f /etc/fadogen-qualification-vm").await;
    Connected {
        fixture,
        db,
        secret,
        team,
        server_id,
        server,
        ssh,
    }
}
