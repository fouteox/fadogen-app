use super::*;

/// The proxy container's identity, or a panic carrying the proxy's state.
pub(super) async fn proxy_id(ssh: &SshClient) -> String {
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

pub(super) async fn prepare(db: &sqlx::SqlitePool, server: &Server, fixture: &Fixture) {
    service::prepare_proxy(db, server, &fixture.proxy_image, &CancellationToken::new())
        .await
        .unwrap();
}

pub(super) async fn ensure(
    ssh: &SshClient,
    db: &sqlx::SqlitePool,
    server: &Server,
    fixture: &Fixture,
) {
    if !ssh
        .exec_raw("test -S .config/fadogen/caddy/admin.sock")
        .await
        .unwrap()
        .success()
    {
        prepare(db, server, fixture).await;
    }
}

pub(super) async fn configuration(ssh: &SshClient) -> String {
    checked(
        ssh,
        "curl -sS --fail --unix-socket .config/fadogen/caddy/admin.sock http://localhost/config/",
    )
    .await
}

/// Replaces the proxy under the live site `host`: an image that never starts
/// gives way to the one before it, then a new image takes over.
///
/// The artifacts are those in place, since the bench points their base to its
/// own ACME authority, and only the image changes. The new one is the same build
/// under another commit's tag than `replaced`, the image in place.
pub(super) async fn upgrade(ssh: &SshClient, client: &reqwest::Client, host: &str, replaced: &str) {
    const APPLY: &[u8] =
        include_bytes!("../../../../../ansible/roles/production_proxy/files/fadogen-caddy-apply");
    ssh.upload("qualification/fadogen-caddy-apply", APPLY)
        .await
        .unwrap();
    checked(
        ssh,
        r#"set -eu
export XDG_RUNTIME_DIR=/run/user/$(id -u)
current=$(sed -n 's/^Image=//p' .config/containers/systemd/caddy.container)
printf '#!/bin/sh\n[ "$1" = run ] && exit 1\nexec /usr/bin/caddy.real "$@"\n' > qualification/caddy
chmod 755 qualification/caddy
printf 'FROM %s\nRUN mv /usr/bin/caddy /usr/bin/caddy.real\nCOPY caddy /usr/bin/caddy\n' "$current" > qualification/dying.containerfile
podman build -t "${current%:*}:sha-$(printf 'd%.0s' $(seq 40))" -f qualification/dying.containerfile qualification
podman tag "$current" "${current%:*}:sha-$(printf 'e%.0s' $(seq 40))""#,
    )
    .await;
    let apply = async |letter: &str| {
        ssh.exec_raw(&format!(
            r#"set -eu
staged=$(mktemp -d)
cp .local/bin/fadogen-caddy-render .config/fadogen/caddy/base.json .config/systemd/user/caddy.socket "$staged"
sed "s/^\(Image=.*:sha-\).*/\1$(printf '{letter}%.0s' $(seq 40))/" .config/containers/systemd/caddy.container > "$staged/caddy.container"
python3 qualification/fadogen-caddy-apply "$staged""#
        ))
        .await
        .unwrap()
    };

    let refused = apply("d").await;
    assert!(!refused.success());
    assert!(
        refused
            .stderr
            .contains("The previous proxy is back in place"),
        "{}",
        refused.stderr
    );
    request(client, host)
        .await
        .expect("the previous proxy serves the site as soon as the refusal is reported");

    let before = proxy_id(ssh).await;
    let applied = apply("e").await;
    assert!(applied.success(), "{}", applied.stderr);
    assert_eq!(applied.stdout.trim(), "changed");
    assert_ne!(proxy_id(ssh).await, before);
    request(client, host)
        .await
        .expect("the new proxy serves the site as soon as it is reported in place");
    let repeated = apply("e").await;
    assert_eq!(repeated.stdout.trim(), "unchanged", "{}", repeated.stderr);

    // The replaced image left the server. The scenarios that follow name it for
    // containers of their own, and find the same build under its tag again.
    checked(
        ssh,
        &format!(
            r#"set -eu
export XDG_RUNTIME_DIR=/run/user/$(id -u)
if podman image exists {replaced}; then echo 'the replaced image is still there' >&2; exit 1; fi
podman tag "$(sed -n 's/^Image=//p' .config/containers/systemd/caddy.container)" {replaced}"#
        ),
    )
    .await;
}
