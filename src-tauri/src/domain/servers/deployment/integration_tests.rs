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

/// The file whose creation ends every WebSocket probe.
const PROBE_STOP: &str = "qualification/websocket-probe.stop";

/// A WebSocket the bench's probe holds through the production proxy. The probe
/// runs inside the VM, so its timestamps share the proxy's clock.
struct StreamProbe {
    host: &'static str,
    log: String,
}

impl StreamProbe {
    async fn open(ssh: &SshClient, host: &'static str) -> Self {
        let log = format!("qualification/websocket-{host}.log");
        checked(
            ssh,
            &format!(
                "rm -f {PROBE_STOP}; setsid nohup python3 qualification/websocket-probe.py --host {host} \
                 --root qualification/root.pem --log {log} --stop {PROBE_STOP} \
                 >{log}.err 2>&1 </dev/null & echo started"
            ),
        )
        .await;
        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                let first = checked(ssh, &format!("head -n 1 {log} 2>/dev/null || true")).await;
                if first.contains(r#""open""#) {
                    break;
                }
                assert!(
                    !first.contains(r#""refused""#),
                    "the proxy refused the WebSocket: {first}"
                );
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        })
        .await
        .expect("the WebSocket probe must open");
        Self { host, log }
    }

    /// The probe's final event, once every probe has been asked to stop.
    async fn outcome(&self, ssh: &SshClient) -> serde_json::Value {
        tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                let last = checked(ssh, &format!("tail -n 1 {}", self.log)).await;
                let event: serde_json::Value = serde_json::from_str(&last).unwrap();
                if event["event"] != "open" {
                    break event;
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        })
        .await
        .expect("the WebSocket probe must end")
    }
}

/// The VM's wall clock, in seconds.
async fn vm_clock(ssh: &SshClient) -> f64 {
    checked(ssh, "date +%s.%N").await.parse().unwrap()
}

/// When the proxy received the last `/load` between `start` and `end`, from its own log.
async fn last_load(ssh: &SshClient, start: f64, end: f64) -> f64 {
    checked(
        ssh,
        "XDG_RUNTIME_DIR=/run/user/$(id -u) podman logs fadogen-caddy 2>&1",
    )
    .await
    .lines()
    .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
    .filter(|entry| {
        entry["logger"] == "admin.api"
            && entry["msg"] == "received request"
            && entry["uri"] == "/load"
    })
    .filter_map(|entry| entry["ts"].as_f64())
    .filter(|ts| (start..=end).contains(ts))
    .reduce(f64::max)
    .expect("the switch reloads the proxy")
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
    let fingerprint = russh::keys::PublicKey::from_openssh(&fixture.host_public_key)
        .unwrap()
        .fingerprint(Default::default())
        .to_string();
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
        .link(
            &team,
            &server_id,
            shared_tests::request(),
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
        .link(&team, &server_id, other, "Other app".into(), None)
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
    // One WebSocket on the switching site and one on the other site, held
    // across the switch reload.
    let switching = StreamProbe::open(&ssh, "shared.example.com").await;
    let other_site = StreamProbe::open(&ssh, "retained.example.com").await;
    let started = vm_clock(&ssh).await;
    let second = service::deploy(&db, &server, &linked.request(), &image('b'))
        .await
        .unwrap();
    let returned = vm_clock(&ssh).await;
    assert_eq!(second.active, "green");
    assert_eq!(second.previous_image.as_deref(), Some(image('a').as_str()));
    checked(&ssh, &format!("touch {PROBE_STOP}")).await;
    let reload = last_load(&ssh, started, returned).await;
    let blue_stopped: f64 = checked(
        &ssh,
        &format!(
            "export XDG_RUNTIME_DIR=/run/user/$(id -u); date -d \"$(systemctl --user show \
             fadogen-{}-blue.service -p InactiveEnterTimestamp --value --timestamp=us+utc)\" +%s.%N",
            linked.id
        ),
    )
    .await
    .parse()
    .unwrap();
    eprintln!(
        "MEASURED: the switch reloaded the proxy {:.2} s after the deployment started; \
         the old colour stopped {:.2} s and the deployment returned {:.2} s after the reload",
        reload - started,
        blue_stopped - reload,
        returned - reload
    );
    let mut outcomes = Vec::new();
    for probe in [&switching, &other_site] {
        let outcome = probe.outcome(&ssh).await;
        let since = |key: &str| outcome[key].as_f64().map(|time| time - reload);
        eprintln!(
            "MEASURED: WebSocket of {}: {} {:.2} s after the reload, last echo {:?} s after it, {} echoes",
            probe.host,
            outcome["event"],
            since("t").unwrap(),
            since("lastEcho"),
            outcome["echoes"]
        );
        outcomes.push(outcome);
    }
    let [switching_outcome, other_outcome] = <[serde_json::Value; 2]>::try_from(outcomes).unwrap();
    let closed = |outcome: &serde_json::Value| {
        (outcome["event"] == "closed").then(|| outcome["t"].as_f64().unwrap() - reload)
    };
    // Checked before the routes are read, so a route without a close delay
    // fails on the stream it closed rather than on its missing field.
    assert!(
        closed(&other_outcome).is_none_or(|after| after >= 5.0),
        "another site's WebSocket closed at the switch reload"
    );
    let routes: serde_json::Value = serde_json::from_str(
        &checked(
            &ssh,
            "curl -sS --fail --unix-socket .config/fadogen/caddy/admin.sock \
             http://localhost/config/apps/http/servers/https/routes",
        )
        .await,
    )
    .unwrap();
    let delays: Vec<(String, f64)> = [switching.host, other_site.host]
        .iter()
        .map(|host| {
            let route = routes
                .as_array()
                .unwrap()
                .iter()
                .find(|route| route["match"][0]["host"][0] == *host)
                .unwrap();
            let delay = route["handle"][0]["stream_close_delay"]
                .as_str()
                .and_then(|delay| delay.strip_suffix('s'))
                .unwrap_or_else(|| {
                    panic!("the route of {host} carries a stream close delay in seconds")
                })
                .parse()
                .unwrap();
            (host.to_string(), delay)
        })
        .collect();
    let delay = delays[0].1;
    assert!(
        delays.iter().all(|(_, other)| *other == delay),
        "every site route carries the same close delay: {delays:?}"
    );
    // Caddy starts the close timer once it has received the /load.
    assert!(
        closed(&other_outcome).is_none_or(|after| after >= delay),
        "another site's WebSocket closed before the {delay} s delay"
    );
    // One probe cycle: an echo every quarter second, and the drain polls
    // its connections every second.
    let margin = 1.0;
    let after = closed(&switching_outcome)
        .expect("the switching site's WebSocket closes by the end of the drain");
    assert!(
        switching_outcome["lastEcho"].as_f64().unwrap() - reload >= delay - margin,
        "the switching site's WebSocket stopped echoing before the {delay} s delay"
    );
    assert!(
        after <= blue_stopped - reload + margin,
        "the switching site's WebSocket outlived the old colour"
    );
    eprintln!(
        "QUALIFIED: both WebSockets outlived the switch reload by the {delay} s close delay, \
         the switching site's on its old colour until the drain stopped it"
    );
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
        assert!(!ci.exec_raw(forbidden).await.unwrap().success());
    }
    let deployed = ci.exec_raw(&image('b')).await.unwrap();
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

/// Loads `config` through the proxy's admin socket, forced or not, and returns
/// the HTTP status with the response body.
async fn load(ssh: &SshClient, config: &serde_json::Value, forced: bool) -> (String, String) {
    let staged = format!("qualification/load-{}.json", uuid::Uuid::new_v4());
    ssh.upload(&staged, config.to_string().as_bytes())
        .await
        .unwrap();
    let header = if forced {
        "-H 'Cache-Control: must-revalidate'"
    } else {
        ""
    };
    let answer = checked(ssh, &format!(
        "curl -sS -o qualification/load-answer -w '%{{http_code}}' --unix-socket .config/fadogen/caddy/admin.sock \
         -H 'Content-Type: application/json' {header} --data-binary @{staged} http://localhost/load; \
         rm -f {staged}; echo; cat qualification/load-answer"
    ))
    .await;
    let (status, body) = answer.split_once('\n').unwrap_or((answer.as_str(), ""));
    (status.to_string(), body.to_string())
}

/// The proxy container's identity, or a panic carrying the proxy's state.
async fn proxy_id(ssh: &SshClient) -> String {
    let runtime = "export XDG_RUNTIME_DIR=/run/user/$(id -u);";
    let output = ssh
        .exec_raw(&format!(
            "{runtime} podman inspect fadogen-caddy --format '{{{{.Id}}}}'"
        ))
        .await
        .unwrap();
    if output.success() {
        return output.stdout.trim().to_string();
    }
    let state = ssh
        .exec_raw(&format!(
            "{runtime} podman ps -a; systemctl --user status caddy.service caddy.socket --no-pager; \
             journalctl --user -u caddy.service -n 120 --no-pager; \
             journalctl _SYSTEMD_USER_UNIT=caddy.service -n 120 --no-pager"
        ))
        .await
        .unwrap();
    panic!(
        "the proxy container is missing: {}\n{}\n{}",
        output.stderr, state.stdout, state.stderr
    );
}

#[tokio::test]
#[ignore = "requires the opt-in disposable VM SSH/ACME fixture"]
async fn dns01_token_over_real_ssh() {
    use crate::domain::dns01::provider::Dns01Provider;
    use crate::domain::servers::provisioning::dns01_token;

    let Connected {
        fixture,
        db,
        mut server,
        ssh,
        ..
    } = connect_fixture().await;
    let admin = ".config/fadogen/caddy/admin.sock";
    if ssh
        .exec_raw(&format!("test -S {admin}"))
        .await
        .unwrap()
        .exit_code
        != 0
    {
        service::prepare_proxy(
            &db,
            &server,
            &fixture.proxy_image,
            &CancellationToken::new(),
        )
        .await
        .unwrap();
    }
    let proxy = proxy_id(&ssh).await;
    let original: serde_json::Value = serde_json::from_str(
        &checked(
            &ssh,
            &format!("curl -sS --fail --unix-socket {admin} http://localhost/config/"),
        )
        .await,
    )
    .unwrap();

    let credential = dns01_token::credential(Dns01Provider::Cloudflare, "example.com").unwrap();
    let token_a = format!("measuredTokenA{}", "a".repeat(26));
    let mut transcript = Vec::new();
    dns01_token::deposit_token(
        &db,
        &server,
        &credential,
        &token_a,
        &CancellationToken::new(),
        &mut |event| {
            if let crate::domain::servers::provisioning::model::ProvisioningEvent::Log(line) = event
            {
                transcript.push(line);
            }
        },
    )
    .await
    .unwrap();
    let token = ".config/fadogen/caddy/dns01/cloudflare/example.com.token";
    assert_eq!(
        checked(
            &ssh,
            &format!(
                "stat -c '%U %G %a' .config/fadogen/caddy/dns01 .config/fadogen/caddy/dns01/cloudflare {token}"
            )
        )
        .await,
        "deploy deploy 700\ndeploy deploy 700\ndeploy deploy 600"
    );
    assert_eq!(checked(&ssh, &format!("cat {token}")).await, token_a);
    assert!(
        transcript
            .iter()
            .any(|line| line.contains("Force the running proxy to read its token files again")),
        "the deposit reaches the forced reload"
    );
    assert_eq!(
        proxy_id(&ssh).await,
        proxy,
        "the deposit never recreates Caddy"
    );
    eprintln!("MEASURED: token file deploy:deploy 0600 in a 0700 directory, proxy container kept");

    // A bench policy names the token by `{file.*}`; no route uses it, so no
    // certificate is requested. The pinned module validates the resolved
    // value at provisioning and quotes a refused one, which shows what it read.
    let mut bench = original.clone();
    let policy = serde_json::json!({
        "subjects": ["dns01-bench.example.com"],
        "issuers": [{"module": "acme", "challenges": {"dns": {"provider": {
            "name": "cloudflare",
            "api_token": "{file./etc/caddy/dns01/cloudflare/example.com.token}"
        }}}}]
    });
    let policies = bench["apps"]
        .as_object_mut()
        .unwrap()
        .entry("tls")
        .or_insert_with(|| serde_json::json!({}))
        .as_object_mut()
        .unwrap()
        .entry("automation")
        .or_insert_with(|| serde_json::json!({}))
        .as_object_mut()
        .unwrap()
        .entry("policies")
        .or_insert_with(|| serde_json::json!([]));
    policies.as_array_mut().unwrap().insert(0, policy);
    let (status, body) = load(&ssh, &bench, false).await;
    assert_eq!(
        status, "200",
        "the bench configuration loads with the file's token: {body}"
    );
    eprintln!("MEASURED: a policy naming the token by {{file.*}} loads, HTTP {status}");

    // Caddy logs `config is unchanged` for each identical load it ignores.
    let ignored_loads = "XDG_RUNTIME_DIR=/run/user/$(id -u) podman logs fadogen-caddy 2>&1 \
                         | grep -c 'config is unchanged' || true";
    let refused = "measured-refused-value";
    checked(&ssh, &format!("printf %s {refused} > {token}")).await;
    let ignored = checked(&ssh, ignored_loads).await;
    let (status, body) = load(&ssh, &bench, false).await;
    eprintln!(
        "MEASURED: identical /load without must-revalidate after the file changed: HTTP {status} {body}"
    );
    assert_eq!(status, "200", "an identical load is ignored: {body}");
    let ignored_once = checked(&ssh, ignored_loads).await;
    assert_eq!(
        ignored_once.parse::<u32>().unwrap(),
        ignored.parse::<u32>().unwrap() + 1,
        "Caddy reports the ignored load"
    );
    let (status, body) = load(&ssh, &bench, true).await;
    eprintln!(
        "MEASURED: identical /load with must-revalidate after the file changed: HTTP {status} {body}"
    );
    assert_ne!(status, "200");
    assert!(
        body.contains(refused),
        "the module received the file's new value, not the placeholder: {body}"
    );

    assert_eq!(
        checked(&ssh, ignored_loads).await,
        ignored_once,
        "a forced load is never ignored"
    );

    // The deposit's own reload is forced: Caddy ignores none of it, so the
    // modules read the replaced file.
    let token_b = format!("measuredTokenB{}", "b".repeat(26));
    dns01_token::deposit_token(
        &db,
        &server,
        &credential,
        &token_b,
        &CancellationToken::new(),
        &mut |_| {},
    )
    .await
    .unwrap();
    assert_eq!(checked(&ssh, &format!("cat {token}")).await, token_b);
    assert_eq!(
        checked(&ssh, ignored_loads).await,
        ignored_once,
        "the deposit's reload was not ignored"
    );
    eprintln!("MEASURED: the deposit's reload loaded the configuration again, none ignored");

    // A token for another zone gets its own file and leaves this one as is.
    let other = dns01_token::credential(Dns01Provider::Cloudflare, "example.org").unwrap();
    let token_c = format!("measuredTokenC{}", "c".repeat(26));
    dns01_token::deposit_token(
        &db,
        &server,
        &other,
        &token_c,
        &CancellationToken::new(),
        &mut |_| {},
    )
    .await
    .unwrap();
    assert_eq!(checked(&ssh, &format!("cat {token}")).await, token_b);
    assert_eq!(
        checked(
            &ssh,
            "cat .config/fadogen/caddy/dns01/cloudflare/example.org.token"
        )
        .await,
        token_c
    );
    eprintln!("MEASURED: a second zone's token has its own file, the first one kept");
    let (status, body) = load(&ssh, &original, true).await;
    assert_eq!(
        status, "200",
        "the production configuration is restored: {body}"
    );
    assert_eq!(proxy_id(&ssh).await, proxy);

    // Re-provisioning keeps the token file, its owner and its mode.
    let before = checked(
        &ssh,
        &format!("stat -c '%U %G %a %Y' {token}; sha256sum {token}"),
    )
    .await;
    server.dns_providers = vec![credential, other];
    // This VM was prepared by hand, never by the provisioning playbooks, so
    // its first re-provisioning converges; report what it changed.
    for task in reprovision(&db, server, &fixture).await {
        eprintln!("REPROVISION: changed {task}");
    }
    assert_eq!(
        checked(
            &ssh,
            &format!("stat -c '%U %G %a %Y' {token}; sha256sum {token}")
        )
        .await,
        before,
        "re-provisioning keeps the token file"
    );
    eprintln!("MEASURED: re-provisioning kept the token file, its owner, mode, time and digest");
    eprintln!(
        "QUALIFIED: DNS-01 token deposit, {{file.*}} resolution, forced reload and re-provisioning"
    );
}

/// Re-provisions `server` through the app's real admin runner, with the
/// fixture's public keys, and returns every task header that reported a
/// change, in order.
async fn reprovision(db: &sqlx::SqlitePool, mut server: Server, fixture: &Fixture) -> Vec<String> {
    use crate::domain::servers::provisioning::{model::ProvisioningEvent, service};

    let public = |key: &PathBuf| {
        Some(
            std::fs::read_to_string(key.with_extension("pub"))
                .unwrap()
                .trim()
                .to_string(),
        )
    };
    server.managed_public_key = public(&fixture.deploy_key);
    server.admin_public_key = public(&fixture.admin_key);
    let mut task = String::new();
    let mut changed = Vec::new();
    service::reprovision(db, server, CancellationToken::new(), |event| {
        if let ProvisioningEvent::Log(line) = event {
            if let Some(header) = line
                .strip_prefix("TASK [")
                .or_else(|| line.strip_prefix("RUNNING HANDLER ["))
            {
                task = header.split(']').next().unwrap_or(header).to_owned();
            } else if line.starts_with("changed:") && changed.last() != Some(&task) {
                changed.push(task.clone());
            }
        }
    })
    .await
    .unwrap();
    changed
}

#[tokio::test]
#[ignore = "requires the opt-in disposable VM SSH/ACME fixture"]
async fn reprovisioning_converges_over_real_ssh() {
    let Connected {
        fixture,
        db,
        server,
        ssh,
        ..
    } = connect_fixture().await;
    for task in reprovision(&db, server.clone(), &fixture).await {
        eprintln!("MEASURED: the first re-provisioning changed {task}");
    }
    let changed = reprovision(&db, server, &fixture).await;
    for task in &changed {
        eprintln!("MEASURED: the second re-provisioning changed {task}");
    }
    // The second pass must leave the rootless runtime and the firewall as
    // they are, so a running proxy or connector is never restarted.
    let disruptive: Vec<&String> = changed
        .iter()
        .filter(|task| {
            ["podman : ", "rootless_network : ", "firewall : "]
                .iter()
                .any(|role| task.starts_with(role))
                || task.as_str() == "Protect the deploy home"
        })
        .collect();
    assert!(
        disruptive.is_empty(),
        "the second re-provisioning changed {disruptive:?}"
    );
    assert_eq!(
        checked(&ssh, "stat -c '%U %G %a' /home/deploy")
            .await
            .trim(),
        "deploy deploy 700"
    );
    eprintln!(
        "QUALIFIED: a second re-provisioning changes neither Podman, the firewall nor deploy's home"
    );
}

/// The issuer of the policy the app rendered, retargeted to the bench's local
/// authority: Pebble as the CA, the acmeproxy module presenting the TXT record
/// through the shim to the challenge server Pebble queries, and the zone found
/// through the bench's authoritative server. Its subjects, email and challenge
/// type stay those the app rendered.
fn bench_issuer(policy: &mut serde_json::Value) {
    let issuer = &mut policy["issuers"][0];
    issuer["ca"] = "https://localhost:14000/dir".into();
    issuer["trusted_roots_pem_files"] = serde_json::json!(["/etc/caddy/pebble-server-ca.pem"]);
    let dns = &mut issuer["challenges"]["dns"];
    dns["provider"] = serde_json::json!({"name": "acmeproxy", "endpoint": "http://127.0.0.1:8056"});
    dns["resolvers"] = serde_json::json!(["127.0.0.1:8054"]);
    // The bench's authoritative server holds no TXT record: only the
    // challenge server does, which Pebble queries directly.
    dns["propagation_timeout"] = (-1).into();
}

#[tokio::test]
#[ignore = "requires the opt-in disposable VM SSH/ACME fixture"]
async fn dns01_issuance_over_real_ssh() {
    use crate::domain::dns01::{
        binding::{Dns01Request, tls_policy},
        derivation::Dns01Derivation,
        provider::Dns01Provider,
    };
    use crate::domain::servers::{provisioning::dns01_token, service::ServerService};

    let Connected {
        fixture,
        db,
        secret,
        team,
        server_id,
        server,
        ssh,
    } = connect_fixture().await;
    if ssh
        .exec_raw("test -S .config/fadogen/caddy/admin.sock")
        .await
        .unwrap()
        .exit_code
        != 0
    {
        service::prepare_proxy(
            &db,
            &server,
            &fixture.proxy_image,
            &CancellationToken::new(),
        )
        .await
        .unwrap();
    }
    checked(
        &ssh,
        "cp qualification/pebble-test/certs/pebble.minica.pem .config/fadogen/caddy/pebble-server-ca.pem",
    )
    .await;
    // The HTTP-01 scenario stopped the authority and its DNS for its
    // CA-offline check, and the reboot check expects them stopped again.
    let runtime = "XDG_RUNTIME_DIR=/run/user/$(id -u)";
    let retry = "curl -sS --retry 20 --retry-connrefused --retry-delay 1 -o /dev/null";
    checked(
        &ssh,
        &format!(
            "{runtime} podman start qualification-dns qualification-ca >/dev/null && \
             {retry} --fail --cacert qualification/pebble-test/certs/pebble.minica.pem \
             https://localhost:14000/dir && {retry} http://127.0.0.1:8055/"
        ),
    )
    .await;

    // The token is deposited and recorded as the app does, then the site is
    // linked with the opt-in. Its zone's NS records are the bench's, so the
    // derivation's answer is supplied: Cloudflare for example.net.
    let domain = "early.example.net";
    let credential = dns01_token::credential(Dns01Provider::Cloudflare, "example.net").unwrap();
    let token = format!("issuanceToken{}", "t".repeat(27));
    dns01_token::deposit_token(
        &db,
        &server,
        &credential,
        &token,
        &CancellationToken::new(),
        &mut |_| {},
    )
    .await
    .unwrap();
    let teams = || TeamService::with_key(db.clone(), secret.clone());
    ServerService::new(teams())
        .register_dns01_credential(&team, &server_id, credential)
        .await
        .unwrap();
    let mut request = shared_tests::request();
    request.id = "early".into();
    request.domain = domain.into();
    request.blue_port = 20080;
    request.green_port = 20081;
    let sites = DeploymentSiteService::new(teams());
    let (linked, _) = sites
        .link(
            &team,
            &server_id,
            request,
            "Early".into(),
            Some(Dns01Request {
                derivation: Ok(Dns01Derivation {
                    provider: Dns01Provider::Cloudflare,
                    zone: "example.net".into(),
                }),
                acme_email: Some("ops@example.net".into()),
            }),
        )
        .await
        .unwrap();
    let site = linked.request();
    let dns01 = site.dns01.clone().expect("the link binds the site");
    let mut configuration: serde_json::Value =
        serde_json::from_str(&site.configuration().unwrap()).unwrap();
    assert_eq!(configuration["tls"], tls_policy(domain, &dns01));
    assert_eq!(
        configuration["tls"]["issuers"][0]["challenges"]["dns"]["provider"]["api_token"],
        "{file./etc/caddy/dns01/cloudflare/example.net.token}"
    );
    bench_issuer(&mut configuration["tls"]);

    // The name points elsewhere: only a DNS-01 challenge can prove it.
    checked(
        &ssh,
        &format!(
            "curl -sS --fail -d '{{\"host\":\"{domain}\",\"addresses\":[\"192.0.2.1\"]}}' \
             http://127.0.0.1:8055/add-a"
        ),
    )
    .await;

    let image = format!("ghcr.io/qualification/app:{}", "a".repeat(40));
    let deployed =
        service::deploy_configuration(&db, &server, &site.id, &configuration.to_string(), &image)
            .await
            .unwrap();
    assert_eq!(deployed.domain, domain);

    // Pebble generates a new root each time it starts.
    let root = checked(
        &ssh,
        "curl -sS --fail --cacert qualification/pebble-test/certs/pebble.minica.pem \
         https://localhost:15000/roots/0",
    )
    .await;
    let root = reqwest::Certificate::from_pem(root.as_bytes()).unwrap();
    let address: std::net::SocketAddr = format!("{}:443", fixture.host).parse().unwrap();
    let client = reqwest::Client::builder()
        .no_proxy()
        .add_root_certificate(root)
        .resolve(domain, address)
        .pool_max_idle_per_host(0)
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    let body = wait_https(&client, domain).await;
    assert!(body.contains("Hostname:"), "{body}");
    eprintln!("MEASURED: {domain} served over HTTPS with a certificate from the local authority");

    let presented = checked(
        &ssh,
        &format!("{runtime} podman logs qualification-dns01-shim 2>&1"),
    )
    .await;
    eprintln!("MEASURED: acmeproxy shim transcript:\n{presented}");
    assert!(
        presented.contains(&format!("/present _acme-challenge.{domain}")),
        "the TXT record was presented through the DNS module"
    );
    let caddy_log = checked(&ssh, &format!("{runtime} podman logs fadogen-caddy 2>&1")).await;
    let issued = caddy_log
        .lines()
        .filter(|line| line.contains(domain) && line.contains("dns-01"))
        .collect::<Vec<_>>();
    eprintln!("MEASURED: Caddy's DNS-01 lines:\n{}", issued.join("\n"));
    assert!(!issued.is_empty(), "Caddy solved a dns-01 challenge");
    assert!(
        !caddy_log.contains(&token),
        "the token never appears in Caddy's log"
    );
    let served = checked(
        &ssh,
        "curl -sS --fail --unix-socket .config/fadogen/caddy/admin.sock http://localhost/config/",
    )
    .await;
    assert!(
        !served.contains(&token),
        "the token never appears in the configuration the admin API serves"
    );
    let served: serde_json::Value = serde_json::from_str(&served).unwrap();
    assert_eq!(
        served["apps"]["tls"]["automation"]["policies"][0], configuration["tls"],
        "the site's policy comes first"
    );

    // Removing the site takes its policy with its route.
    service::remove(&db, &server, &site.id).await.unwrap();
    let served: serde_json::Value = serde_json::from_str(
        &checked(
            &ssh,
            "curl -sS --fail --unix-socket .config/fadogen/caddy/admin.sock http://localhost/config/",
        )
        .await,
    )
    .unwrap();
    assert!(
        !served.to_string().contains(domain),
        "no route nor policy names the removed site"
    );
    checked(
        &ssh,
        &format!("{runtime} podman stop qualification-ca qualification-dns >/dev/null"),
    )
    .await;
    eprintln!(
        "QUALIFIED: a site linked with DNS-01 obtains its certificate before pointing to the server"
    );
}
