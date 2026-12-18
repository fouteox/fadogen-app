//! Opt-in qualification of the admin socket of the Proxy local against a
//! real Caddy (issues #313 and #315).
//!
//! It compiles on every platform. The mode and file type of the socket are
//! read through the Unix extensions only, Windows keeping the portable
//! checks: the socket, the reload through it, TCP 2019 closed and the
//! restart after a kill.
//!
//! The Caddy bundled under `resources/` runs the main Caddyfile the app
//! renders, from a temporary data directory whose path holds a space as the
//! macOS one does. `FADOGEN_CADDY_BINARY` points at another build, the
//! pinned one of the Linux code bench for instance. Nothing of an
//! installation is read or touched: the HTTP ports move to free loopback
//! ones, so a running Proxy local keeps its own.

use super::caddyfile::{NativeTargets, ServerCertificate, build_main_caddyfile_content};
use crate::domain::services::core::port_check;
use crate::infra::http::reqwest;
use crate::infra::paths;
use rcgen::{BasicConstraints, CertificateParams, IsCa, KeyPair};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

/// The default TCP port of the admin API, which nothing may listen on.
const DEFAULT_ADMIN_PORT: u16 = 2019;

fn caddy_binary() -> PathBuf {
    std::env::var_os("FADOGEN_CADDY_BINARY")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("resources")
                .join(paths::caddy_binary_name())
        })
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .expect("a loopback port must be bindable")
        .local_addr()
        .expect("a bound listener must have an address")
        .port()
}

/// A throwaway root the `pki` block of the main Caddyfile loads.
fn write_ca(dir: &Path) -> (PathBuf, PathBuf) {
    let key = KeyPair::generate().expect("a CA key");
    let mut params = CertificateParams::default();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let cert = params.self_signed(&key).expect("a CA certificate");
    let (cert_path, key_path) = (dir.join("root.crt"), dir.join("root.key"));
    std::fs::write(&cert_path, cert.pem()).expect("write the CA certificate");
    std::fs::write(&key_path, key.serialize_pem()).expect("write the CA key");
    (cert_path, key_path)
}

/// The main Caddyfile the app renders around `socket`, its HTTP ports moved
/// to `http` and `https`.
fn write_main_caddyfile(dir: &Path, socket: &Path, http: u16, https: u16) -> PathBuf {
    let (cert, key) = write_ca(dir);
    let phpinfo_dir = dir.join("phpinfo");
    let content = build_main_caddyfile_content(
        &cert.to_string_lossy(),
        &key.to_string_lossy(),
        // Any pair Caddy can load: nothing here connects over TLS.
        &ServerCertificate {
            cert: &cert.to_string_lossy(),
            key: &key.to_string_lossy(),
        },
        &NativeTargets {
            phpinfo_dir: &phpinfo_dir.to_string_lossy(),
            php_address: "127.0.0.1:9",
        },
        "",
        &socket.to_string_lossy(),
    );
    assert!(content.contains("    skip_install_trust\n"), "{content}");
    let content = content.replacen(
        "    skip_install_trust\n",
        &format!("    skip_install_trust\n    http_port {http}\n    https_port {https}\n"),
        1,
    );
    std::fs::create_dir_all(dir.join("projects")).expect("the projects directory");
    let caddyfile = dir.join("Caddyfile");
    std::fs::write(&caddyfile, content).expect("write the Caddyfile");
    caddyfile
}

/// `caddy run` as `start_caddy_internal` launches it, its log in `log`.
fn spawn_caddy(data: &Path, caddyfile: &Path, log: &Path) -> Child {
    let log = std::fs::File::create(log).expect("the Caddy log");
    Command::new(caddy_binary())
        .env("XDG_DATA_HOME", data)
        .env("XDG_CONFIG_HOME", data)
        .args(["run", "--config"])
        .arg(caddyfile)
        .args(["--adapter", "caddyfile"])
        .stdout(Stdio::null())
        .stderr(log)
        .spawn()
        .expect("the Caddy binary must start")
}

/// `caddy reload` as `reload_caddy_internal` runs it: the address comes from
/// the Caddyfile alone.
fn reload(caddyfile: &Path) -> Output {
    Command::new(caddy_binary())
        .args(["reload", "--config"])
        .arg(caddyfile)
        .output()
        .expect("caddy reload must run")
}

/// Kills the Caddy of a test whatever its assertions do.
struct KillOnDrop(Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

async fn body(port: u16) -> String {
    reqwest::get(format!("http://127.0.0.1:{port}/"))
        .await
        .expect("the probe must answer")
        .text()
        .await
        .expect("a body")
}

/// Waits until the Caddy of `caddy` listens on `http` and its socket file
/// exists, failing with its log if it exits first.
async fn wait_until_ready(caddy: &mut KillOnDrop, socket: &Path, http: u16, log: &Path) {
    let pid = caddy.0.id();
    let deadline = Instant::now() + Duration::from_secs(20);
    while !(socket.exists() && port_check::is_listening_as(http, pid).unwrap()) {
        if let Some(status) = caddy.0.try_wait().unwrap() {
            let log = std::fs::read_to_string(log).unwrap();
            panic!("Caddy exited with {status}: {log}");
        }
        assert!(Instant::now() < deadline, "Caddy never became ready");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// The socket file is there. Under Unix it is also a socket in mode `0600`.
/// Windows exposes neither, the file relying on the ACL it inherits from the
/// app data directory, which only the Windows bench checks.
#[cfg(unix)]
fn assert_socket_file(socket: &Path) {
    use std::os::unix::fs::{FileTypeExt, PermissionsExt};
    let metadata = std::fs::metadata(socket).unwrap();
    assert!(metadata.file_type().is_socket());
    assert_eq!(metadata.permissions().mode() & 0o777, 0o600);
}

#[cfg(not(unix))]
fn assert_socket_file(socket: &Path) {
    assert!(socket.exists());
}

/// Adds a route and reloads through the socket: the route answering proves
/// the running instance took the new configuration, the process kept.
async fn assert_reload_through_socket(
    caddy: &mut KillOnDrop,
    root: &Path,
    caddyfile: &Path,
    reply: &str,
) {
    let probe = free_port();
    std::fs::write(
        root.join("projects").join(format!("{reply}.caddy")),
        format!("http://127.0.0.1:{probe} {{\n    respond \"{reply}\"\n}}\n"),
    )
    .unwrap();
    let output = reload(caddyfile);
    assert!(
        output.status.success(),
        "the reload must reach the socket: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(body(probe).await, reply);
    assert!(caddy.0.try_wait().unwrap().is_none());
}

#[tokio::test]
#[ignore = "runs a real Caddy"]
async fn the_proxy_local_serves_its_admin_api_on_the_private_socket_only() {
    let root = tempfile::TempDir::new().expect("a temporary directory");
    // The data directory is left for Caddy to create, as on a fresh install.
    let data = root.path().join("Application Support");
    let socket = data.join("caddy").join("admin.sock");
    let (http, https) = (free_port(), free_port());
    let caddyfile = write_main_caddyfile(root.path(), &socket, http, https);

    let log = root.path().join("caddy.log");
    let mut caddy = KillOnDrop(spawn_caddy(&data, &caddyfile, &log));
    let pid = caddy.0.id();
    wait_until_ready(&mut caddy, &socket, http, &log).await;

    assert_socket_file(&socket);
    assert!(
        !port_check::is_listening_as(DEFAULT_ADMIN_PORT, pid).unwrap(),
        "the admin API must not listen on TCP {DEFAULT_ADMIN_PORT}"
    );

    assert_reload_through_socket(&mut caddy, root.path(), &caddyfile, "reloaded").await;
    assert!(!port_check::is_listening_as(DEFAULT_ADMIN_PORT, pid).unwrap());
}

#[tokio::test]
#[ignore = "runs a real Caddy"]
async fn a_killed_proxy_local_restarts_over_its_stale_socket() {
    // A Proxy local killed without cleanup leaves its socket file behind.
    // The next start must take the path over rather than fail on it.
    let root = tempfile::TempDir::new().expect("a temporary directory");
    let data = root.path().join("Application Support");
    let socket = data.join("caddy").join("admin.sock");
    let (http, https) = (free_port(), free_port());
    let caddyfile = write_main_caddyfile(root.path(), &socket, http, https);

    let log = root.path().join("caddy.log");
    let mut first = KillOnDrop(spawn_caddy(&data, &caddyfile, &log));
    wait_until_ready(&mut first, &socket, http, &log).await;
    first.0.kill().expect("kill the first Caddy");
    first.0.wait().expect("reap the first Caddy");
    assert!(
        socket.exists(),
        "the kill must leave the socket file behind"
    );

    let log = root.path().join("caddy-restarted.log");
    let mut caddy = KillOnDrop(spawn_caddy(&data, &caddyfile, &log));
    let pid = caddy.0.id();
    wait_until_ready(&mut caddy, &socket, http, &log).await;

    assert_socket_file(&socket);
    assert_reload_through_socket(&mut caddy, root.path(), &caddyfile, "restarted").await;
    assert!(!port_check::is_listening_as(DEFAULT_ADMIN_PORT, pid).unwrap());
}

#[tokio::test]
#[ignore = "runs a real Caddy"]
async fn a_socket_path_too_long_stops_caddy_instead_of_leaving_it_without_api() {
    // `sun_path` holds 104 bytes under macOS and 108 under Linux and
    // Windows. Past it, Caddy must fail its start, which the singleton watch
    // reports, rather than serve on without the API every reload needs.
    let root = tempfile::TempDir::new().expect("a temporary directory");
    let data = root.path().join("d".repeat(120));
    let socket = data.join("caddy").join("admin.sock");
    let caddyfile = write_main_caddyfile(root.path(), &socket, free_port(), free_port());

    let log = root.path().join("caddy.log");
    let mut caddy = KillOnDrop(spawn_caddy(&data, &caddyfile, &log));
    let deadline = Instant::now() + Duration::from_secs(20);
    let status = loop {
        if let Some(status) = caddy.0.try_wait().unwrap() {
            break status;
        }
        assert!(Instant::now() < deadline, "Caddy kept running");
        tokio::time::sleep(Duration::from_millis(100)).await;
    };

    assert!(!status.success());
    let log = std::fs::read_to_string(&log).unwrap();
    assert!(
        log.contains("administration endpoint"),
        "the failure must name the admin endpoint: {log}"
    );
}
