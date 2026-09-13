//! Opt-in qualification against a disposable VM's real OpenSSH, OCI registry and ACME CA.
use super::{service, shared::DeploymentSiteService, shared_tests};
use crate::domain::servers::provisioning::post_provision;
use crate::domain::teams::{model::Server, service::TeamService};
use crate::infra::{
    http::reqwest,
    ssh::{SshAuth, SshClient, SshConfig},
};
use serde::Deserialize;
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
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
    let output = ssh.exec(command).await.unwrap();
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

fn ci_config(fixture: &Fixture, fingerprint: &str) -> SshConfig {
    SshConfig {
        host: fixture.host.clone(),
        port: fixture.port,
        username: "deploy".into(),
        auth: SshAuth::PrivateKey {
            pem: std::fs::read_to_string(&fixture.ci_key).unwrap(),
            passphrase: None,
        },
        expected_host_key: Some(fingerprint.into()),
    }
}

#[tokio::test]
#[ignore = "requires the opt-in disposable OrbStack SSH/ACME fixture"]
async fn deployment_over_real_ssh_and_acme() {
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
    let fingerprint = russh::keys::PublicKey::from_openssh(&fixture.host_public_key)
        .unwrap()
        .fingerprint(Default::default())
        .to_string();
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
    eprintln!("Preparing actual production proxy through the admin runner");
    service::prepare_proxy(
        &db,
        &server,
        &fixture.proxy_image,
        &CancellationToken::new(),
    )
    .await
    .unwrap();
    let id_command =
        "XDG_RUNTIME_DIR=/run/user/$(id -u) podman inspect fadogen-caddy --format '{{.Id}}'";
    let proxy_id = checked(&ssh, id_command).await;
    service::prepare_proxy(
        &db,
        &server,
        &fixture.proxy_image,
        &CancellationToken::new(),
    )
    .await
    .unwrap();
    assert_eq!(
        checked(&ssh, id_command).await,
        proxy_id,
        "unchanged preparation must not recreate Caddy"
    );

    // Change only the issuer and its trust root inside this disposable fixture.
    // The deployed image, sockets, renderer, Units and application executor are unchanged.
    checked(&ssh, r#"python3 - <<'PY'
import json, pathlib, shutil
root = pathlib.Path.home() / '.config/fadogen/caddy'
shutil.copyfile(pathlib.Path.home() / 'qualification/pebble-test/certs/pebble.minica.pem', root / 'pebble-server-ca.pem')
p = root / 'base.json'
config = json.loads(p.read_text())
config['apps']['tls'] = {'automation': {'policies': [{'issuers': [{'module': 'acme', 'ca': 'https://localhost:14000/dir', 'trusted_roots_pem_files': ['/etc/caddy/pebble-server-ca.pem'], 'challenges': {'tls-alpn': {'disabled': True}}}]}]}}
p.write_text(json.dumps(config))
PY"#).await;
    let root =
        reqwest::Certificate::from_pem(&std::fs::read(&fixture.root_certificate).unwrap()).unwrap();
    let address: std::net::SocketAddr = format!("{}:443", fixture.host).parse().unwrap();
    let client = reqwest::Client::builder()
        .no_proxy()
        .add_root_certificate(root)
        .resolve("shared.example.com", address)
        .resolve("retained.example.com", address)
        .pool_max_idle_per_host(0)
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    let sites = DeploymentSiteService::new(TeamService::with_key(db.clone(), secret));
    let (linked, _) = sites
        .link(&team, &server_id, shared_tests::request(), "App".into())
        .await
        .unwrap();
    let mut other = shared_tests::request();
    other.id = "retained".into();
    other.domain = "retained.example.com".into();
    other.blue_port = 19080;
    other.green_port = 19081;
    let (retained, _) = sites
        .link(&team, &server_id, other, "Other app".into())
        .await
        .unwrap();
    let image = |letter: char| {
        format!(
            "ghcr.io/qualification/app:{}",
            letter.to_string().repeat(40)
        )
    };
    let first = service::deploy(&db, &server, &linked.request(), &image('a'))
        .await
        .unwrap();
    assert_eq!(first.active, "blue");
    let body = wait_https(&client, &linked.configuration.domain).await;
    let connection = checked(&ssh, "printf '%s' \"$SSH_CONNECTION\"").await;
    let client_ip = connection.split_whitespace().next().unwrap();
    assert!(
        body.contains(&format!("X-Forwarded-For: {client_ip}")),
        "proxy must preserve the actual client address"
    );
    service::deploy(&db, &server, &retained.request(), &image('a'))
        .await
        .unwrap();
    wait_https(&client, &retained.configuration.domain).await;
    eprintln!(
        "SSH deployment and real HTTP-01 issuance passed; testing releases under HTTPS traffic"
    );

    let stop = CancellationToken::new();
    let traffic_stop = stop.clone();
    let requests = Arc::new(AtomicUsize::new(0));
    let failures = Arc::new(AtomicUsize::new(0));
    let count = requests.clone();
    let errors = failures.clone();
    let traffic_client = client.clone();
    let traffic = tokio::spawn(async move {
        while !traffic_stop.is_cancelled() {
            for host in ["shared.example.com", "retained.example.com"] {
                match request(&traffic_client, host).await {
                    Ok(body) if body.contains("Hostname:") => {
                        count.fetch_add(1, Ordering::Relaxed);
                    }
                    _ => {
                        errors.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });
    let second = service::deploy(&db, &server, &linked.request(), &image('b'))
        .await
        .unwrap();
    assert_eq!(second.active, "green");
    assert_eq!(second.previous_image.as_deref(), Some(image('a').as_str()));
    eprintln!("Green release passed; waiting for the real 180-second readiness rejection");
    assert!(
        service::deploy(&db, &server, &linked.request(), &image('c'))
            .await
            .is_err(),
        "unready image must fail"
    );
    assert_eq!(
        service::list(&db, &server)
            .await
            .unwrap()
            .iter()
            .find(|site| site.id == linked.id)
            .unwrap()
            .image,
        image('b')
    );
    assert_eq!(
        service::rollback(&db, &server, &linked.id)
            .await
            .unwrap()
            .image,
        image('a')
    );
    eprintln!("Unready release rejected and rollback passed; testing restricted SSH");
    service::configure_key(
        &db,
        &server,
        &linked.id,
        &std::fs::read_to_string(&fixture.ci_public_key).unwrap(),
    )
    .await
    .unwrap();
    let ci = SshClient::connect(ci_config(&fixture, &fingerprint))
        .await
        .unwrap();
    for forbidden in ["id", "remove", "rollback"] {
        assert!(!ci.exec(forbidden).await.unwrap().success());
    }
    let deployed = ci.exec(&image('b')).await.unwrap();
    assert!(
        deployed.success(),
        "restricted CI deployment failed: {}",
        deployed.stderr
    );
    let result: super::SiteDeployment = serde_json::from_str(deployed.stdout.trim()).unwrap();
    assert_eq!(result.id, linked.id);
    assert_eq!(result.image, image('b'));
    stop.cancel();
    traffic.await.unwrap();
    assert!(requests.load(Ordering::Relaxed) > 0);
    assert_eq!(failures.load(Ordering::Relaxed), 0);
    eprintln!("Traffic and restricted deployment passed; testing removal and key revocation");

    sites
        .request_removal(&team, &server_id, &linked.id)
        .await
        .unwrap();
    service::remove(&db, &server, &linked.id).await.unwrap();
    sites
        .finish_removal(&team, &server_id, &linked.id)
        .await
        .unwrap();
    assert!(
        SshClient::connect(ci_config(&fixture, &fingerprint))
            .await
            .is_err(),
        "removed key must no longer authenticate"
    );
    assert!(
        !ci.exec(&image('b')).await.unwrap().success(),
        "authenticated old session must not recreate the site"
    );
    assert!(
        service::deploy(&db, &server, &linked.request(), &image('b'))
            .await
            .is_err(),
        "stale app must not recreate the site"
    );
    assert_eq!(service::list(&db, &server).await.unwrap().len(), 1);
    wait_https(&client, &retained.configuration.domain).await;
    checked(&ssh, "export XDG_RUNTIME_DIR=/run/user/$(id -u); podman stop qualification-ca qualification-dns; systemctl --user restart caddy.service").await;
    wait_https(&client, &retained.configuration.domain).await;
    sqlx::query("UPDATE ssh_known_hosts SET fingerprint = 'SHA256:wrong' WHERE server_id = ?")
        .bind(&server_id)
        .execute(&db)
        .await
        .unwrap();
    assert!(
        service::list(&db, &server).await.is_err(),
        "mismatched SSH pin must fail"
    );
    eprintln!(
        "QUALIFIED: {} HTTPS requests, zero failures; real restricted SSH, revocation, stale-client refusal and CA-offline proxy restart passed",
        requests.load(Ordering::Relaxed)
    );
}
