use super::*;
use crate::domain::servers::deployment::shared::DeploymentEnvironment;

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

/// Deploys `image` as the site's workflow does, through its restricted key.
async fn ci_deploy(ci: &SshClient, image: &str) -> super::super::SiteDeployment {
    let deployed = ci.exec_raw(image).await.unwrap();
    assert!(
        deployed.success(),
        "restricted CI deployment failed: {}",
        deployed.stderr
    );
    serde_json::from_str(deployed.stdout.trim()).unwrap()
}

#[tokio::test]
#[ignore = "requires the opt-in disposable VM SSH/ACME fixture"]
async fn deployment_over_real_ssh_and_acme() {
    let Connected {
        fixture,
        db,
        secret,
        team,
        server_id,
        server,
        ssh,
    } = connect_fixture().await;
    let fingerprint = fixture.fingerprint();
    proxy::prepare(&db, &server, &fixture).await;
    let first_proxy = proxy::proxy_id(&ssh).await;
    proxy::prepare(&db, &server, &fixture).await;
    assert_eq!(
        proxy::proxy_id(&ssh).await,
        first_proxy,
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
    let client = fixture.client(
        &std::fs::read(&fixture.root_certificate).unwrap(),
        &["shared.example.com", "retained.example.com"],
    );
    let sites = DeploymentSiteService::new(TeamService::with_key(db.clone(), secret));
    let (linked, _) = sites
        .link(
            &team,
            &server_id,
            shared_tests::request(),
            DeploymentEnvironment::Production,
            "App".into(),
            None,
        )
        .await
        .unwrap();
    let mut other = shared_tests::request();
    other.id = "retained".into();
    other.domain = "retained.example.com".into();
    other.blue_port = 19080;
    other.green_port = 19081;
    let (retained, _) = sites
        .link(
            &team,
            &server_id,
            other,
            DeploymentEnvironment::Production,
            "Other app".into(),
            None,
        )
        .await
        .unwrap();
    let image = |letter: char| {
        format!(
            "ghcr.io/qualification/app:{}",
            letter.to_string().repeat(40)
        )
    };
    // The path the app offers: the key of a site never deployed, then the
    // first push of its workflow. A first release that fails keeps the site.
    service::configure_key(
        &db,
        &server,
        &linked.request(),
        &std::fs::read_to_string(&fixture.ci_public_key).unwrap(),
    )
    .await
    .unwrap();
    let ci = SshClient::connect(ci_config(&fixture, &fingerprint))
        .await
        .unwrap();
    assert!(!ci.exec_raw(&image('d')).await.unwrap().success());
    let first = ci_deploy(&ci, &image('a')).await;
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

    let traffic_client = client.clone();
    let traffic = tokio::spawn(async move {
        let mut requests = 0_usize;
        let mut failures = 0_usize;
        while !traffic_stop.is_cancelled() {
            for host in ["shared.example.com", "retained.example.com"] {
                match request(&traffic_client, host).await {
                    Ok(body) if body.contains("Hostname:") => {
                        requests += 1;
                    }
                    _ => {
                        failures += 1;
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        (requests, failures)
    });
    let probes = streams::Probes::open(&ssh).await;
    let second = service::deploy(&db, &server, &linked.request(), &image('b'))
        .await
        .unwrap();
    assert_eq!(second.active, "green");
    assert_eq!(second.previous_image.as_deref(), Some(image('a').as_str()));

    probes.verify(&ssh, &linked.id).await;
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
    for forbidden in ["id", "remove", "rollback", "register"] {
        assert!(!ci.exec_raw(forbidden).await.unwrap().success());
    }
    let result = ci_deploy(&ci, &image('b')).await;
    assert_eq!(result.id, linked.id);
    assert_eq!(result.image, image('b'));
    // Every tag of the bench names one build but the unready one: the releases
    // that serve and roll back keep theirs, the refused candidate leaves.
    let kept = checked(
        &ssh,
        "export XDG_RUNTIME_DIR=/run/user/$(id -u); podman images --format '{{.Repository}}:{{.Tag}}' | grep '^ghcr.io/qualification/app:' | sort",
    )
    .await;
    assert_eq!(
        kept.lines().collect::<Vec<_>>(),
        [image('a'), image('b')],
        "images kept on the server"
    );
    stop.cancel();

    let (requests, failures) = traffic.await.unwrap();
    assert!(requests > 0);
    assert_eq!(failures, 0);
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
        !ci.exec_raw(&image('b')).await.unwrap().success(),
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
    eprintln!("Removal and key revocation passed; testing proxy upgrades under the retained site");
    proxy::upgrade(
        &ssh,
        &client,
        &retained.configuration.domain,
        &fixture.proxy_image,
    )
    .await;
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
        requests
    );
}
