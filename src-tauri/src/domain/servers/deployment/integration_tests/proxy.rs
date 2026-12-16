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
