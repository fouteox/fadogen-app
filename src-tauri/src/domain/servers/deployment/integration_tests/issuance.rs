use super::*;
use crate::domain::servers::deployment::shared::DeploymentEnvironment;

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
    proxy::ensure(&ssh, &db, &server, &fixture).await;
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
            DeploymentEnvironment::Production,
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
    let client = fixture.client(root.as_bytes(), &[domain]);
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
    let served = proxy::configuration(&ssh).await;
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
    let served: serde_json::Value =
        serde_json::from_str(&proxy::configuration(&ssh).await).unwrap();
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
