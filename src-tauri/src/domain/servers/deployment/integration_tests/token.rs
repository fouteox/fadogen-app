use super::*;

use super::{provisioning::reprovision, proxy::proxy_id};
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
    proxy::ensure(&ssh, &db, &server, &fixture).await;
    let proxy = proxy_id(&ssh).await;
    let original: serde_json::Value =
        serde_json::from_str(&proxy::configuration(&ssh).await).unwrap();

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
