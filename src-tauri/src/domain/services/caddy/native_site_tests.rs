//! Opt-in qualification of what a native project's site lets a browser or a
//! tunnel visitor read, against a real Caddy.
//!
//! The site is the one the tunnel of the project renders, its address moved
//! to a free loopback port in plain HTTP so no certificate is involved. Its
//! PHP-FPM is a fake FastCGI responder that answers with the script Caddy
//! asked it to run, so each request shows whether Caddy served a file, ran a
//! script, or refused.
//!
//! The Caddy is the release `bundled-versions.json` pins, fetched once into
//! `src-tauri/.fixtures` and checked against the checksums its release
//! publishes. `FADOGEN_CADDY_BINARY` points at another build.

use super::caddyfile::{ABORT_FIRST, tunnel_caddyfile_content};
use crate::domain::projects::model::VERSION_DEFAULT;
use crate::domain::projects::{DevMode, Project};
use crate::infra::{DOWNLOAD_TIMEOUT, create_download_client, extract_archive};
use sha2::{Digest, Sha512};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// The release asset of the pinned Caddy for this platform.
fn caddy_asset(version: &str) -> String {
    let os = match std::env::consts::OS {
        "macos" => "mac",
        other => other,
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        other => other,
    };
    let extension = if cfg!(windows) { "zip" } else { "tar.gz" };
    format!("caddy_{version}_{os}_{arch}.{extension}")
}

/// The pinned Caddy, from the fixture cache or its release. The tests of
/// this module run on threads of one process, so the fetch happens once and
/// the others wait for it: they would share its archive and staging paths.
async fn caddy_binary() -> PathBuf {
    if let Some(binary) = std::env::var_os("FADOGEN_CADDY_BINARY") {
        return PathBuf::from(binary);
    }
    static PINNED: tokio::sync::OnceCell<PathBuf> = tokio::sync::OnceCell::const_new();
    PINNED.get_or_init(pinned_caddy).await.clone()
}

async fn pinned_caddy() -> PathBuf {
    let pins: serde_json::Value =
        serde_json::from_str(include_str!("../../../../../bundled-versions.json"))
            .expect("bundled-versions.json must be JSON");
    let version = pins["caddy"].as_str().expect("a pinned Caddy version");
    let name = if cfg!(windows) { "caddy.exe" } else { "caddy" };
    // The fixture cache of the other opt-in benches, ignored by git.
    let cache = Path::new(env!("CARGO_MANIFEST_DIR")).join(".fixtures");
    let install = cache.join(format!("caddy-{version}"));
    let binary = install.join(name);
    if binary.exists() {
        return binary;
    }

    let release = format!("https://github.com/caddyserver/caddy/releases/download/v{version}");
    let asset = caddy_asset(version);
    let client = create_download_client(DOWNLOAD_TIMEOUT).expect("a download client");
    let fetch = |url: String| {
        let client = client.clone();
        async move {
            client
                .get(&url)
                .send()
                .await
                .unwrap_or_else(|e| panic!("{url} must be reachable: {e}"))
                .error_for_status()
                .unwrap_or_else(|e| panic!("{url} must be served: {e}"))
                .bytes()
                .await
                .expect("a body")
        }
    };
    let checksums = fetch(format!("{release}/caddy_{version}_checksums.txt")).await;
    let expected = String::from_utf8_lossy(&checksums)
        .lines()
        .find_map(|line| {
            let (digest, file) = line.split_once(char::is_whitespace)?;
            (file.trim() == asset).then(|| digest.to_string())
        })
        .unwrap_or_else(|| panic!("the Caddy release must list {asset}"));
    let bytes = fetch(format!("{release}/{asset}")).await;
    assert_eq!(
        hex::encode(Sha512::digest(&bytes)),
        expected,
        "{asset} must match the checksum its release publishes"
    );

    std::fs::create_dir_all(&cache).expect("the fixture cache directory");
    let staging = format!("caddy-{version}-{}", std::process::id());
    let extension = if cfg!(windows) { "zip" } else { "tar.gz" };
    let archive = cache.join(format!("{staging}.{extension}"));
    std::fs::write(&archive, &bytes).expect("the downloaded archive");
    extract_archive(&archive, &cache, &staging, false).expect("the archive must extract");
    let _ = std::fs::remove_file(&archive);
    if std::fs::rename(cache.join(&staging), &install).is_err() {
        // Another process published the same version first.
        let _ = std::fs::remove_dir_all(cache.join(&staging));
    }
    crate::infra::set_executable(&binary).expect("Caddy must be executable");
    binary
}

pub(super) fn free_port() -> u16 {
    loop {
        let listener =
            std::net::TcpListener::bind("127.0.0.1:0").expect("a loopback port must be bindable");
        let port = listener
            .local_addr()
            .expect("a bound listener must have an address")
            .port();
        // Caddy serves HTTP/3 on the UDP port of the same number, which
        // Windows can reserve while the TCP one is free.
        if std::net::UdpSocket::bind(("0.0.0.0", port)).is_ok() {
            return port;
        }
    }
}

/// Reads one FastCGI record: its type and its content.
async fn read_record(stream: &mut TcpStream) -> Option<(u8, Vec<u8>)> {
    let mut header = [0u8; 8];
    stream.read_exact(&mut header).await.ok()?;
    let length = u16::from_be_bytes([header[4], header[5]]) as usize;
    let padding = header[6] as usize;
    let mut content = vec![0u8; length + padding];
    stream.read_exact(&mut content).await.ok()?;
    content.truncate(length);
    Some((header[1], content))
}

/// One FastCGI name or value length: one byte, or four with the high bit set.
fn param_length(bytes: &[u8], at: &mut usize) -> usize {
    if bytes[*at] & 0x80 == 0 {
        *at += 1;
        bytes[*at - 1] as usize
    } else {
        let length = u32::from_be_bytes([
            bytes[*at] & 0x7f,
            bytes[*at + 1],
            bytes[*at + 2],
            bytes[*at + 3],
        ]);
        *at += 4;
        length as usize
    }
}

/// The value of `name` among the FastCGI params of a request.
fn param(params: &[u8], name: &str) -> Option<String> {
    let mut at = 0;
    while at < params.len() {
        let name_length = param_length(params, &mut at);
        let value_length = param_length(params, &mut at);
        let key = &params[at..at + name_length];
        let value = &params[at + name_length..at + name_length + value_length];
        at += name_length + value_length;
        if key == name.as_bytes() {
            return Some(String::from_utf8_lossy(value).into_owned());
        }
    }
    None
}

fn record(kind: u8, content: &[u8]) -> Vec<u8> {
    let length = u16::try_from(content.len()).expect("a short record");
    let mut out = vec![1, kind, 0, 1];
    out.extend_from_slice(&length.to_be_bytes());
    out.extend_from_slice(&[0, 0]);
    out.extend_from_slice(content);
    out
}

/// A PHP-FPM stand-in: each request answers `php:<SCRIPT_FILENAME>`.
async fn fake_fpm() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a loopback port");
    let port = listener.local_addr().expect("an address").port();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut params = Vec::new();
                while let Some((kind, content)) = read_record(&mut stream).await {
                    match kind {
                        4 => params.extend_from_slice(&content),
                        5 if content.is_empty() => break,
                        _ => {}
                    }
                }
                let script = param(&params, "SCRIPT_FILENAME").unwrap_or_default();
                let body = format!("Content-Type: text/plain\r\n\r\nphp:{script}");
                let mut out = record(6, body.as_bytes());
                out.extend(record(6, b""));
                out.extend(record(3, &[0; 8]));
                let _ = stream.write_all(&out).await;
            });
        }
    });
    port
}

/// Kills the Caddy of a test whatever its assertions do.
pub(super) struct KillOnDrop(Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub(super) fn project(path: &Path) -> Project {
    Project {
        id: "p1".into(),
        path: path.to_string_lossy().into_owned(),
        name: "site".into(),
        local_url: "https://site.dev.localhost".into(),
        php_version: VERSION_DEFAULT.into(),
        watched_directory_id: None,
        mode: DevMode::Native,
        mode_notice_acknowledged: false,
        container_born_on: false,
        octane: false,
        sharing_password: None,
        sharing_password_hash: None,
        container_port: None,
        octane_port: None,
        octane_admin_port: None,
        process_port: None,
        manual_port: None,
        server: crate::domain::projects::server::ProjectServer::Php,
        created_at: String::new(),
        updated_at: String::new(),
    }
}

/// Serves the tunnel site of a native project at `root` on a loopback port,
/// its PHP-FPM replaced by [`fake_fpm`]. Returns the port and the Caddy.
async fn serve(dir: &Path, root: &Path) -> (u16, KillOnDrop) {
    serve_on("127.0.0.1", dir, root).await
}

/// [`serve`], listening on `host`, or on every address when it is empty.
async fn serve_on(host: &str, dir: &Path, root: &Path) -> (u16, KillOnDrop) {
    let fpm = fake_fpm().await;
    let http = free_port();
    let tunnel = tunnel_caddyfile_content(&project(root), "tunnel.test", None, "8.4")
        .expect("the tunnel site renders");
    let fpm_address = crate::domain::services::php::service::fpm_address("8.4").unwrap();
    assert!(tunnel.contains("https://tunnel.test {\n"), "{tunnel}");
    assert!(tunnel.contains("    tls internal\n"), "{tunnel}");
    let site = tunnel
        .replace("https://tunnel.test {", &format!("http://{host}:{http} {{"))
        .replace("    tls internal\n", "")
        .replace(&fpm_address, &format!("127.0.0.1:{fpm}"));
    serve_site(dir, http, &site).await
}

pub(super) async fn serve_site(dir: &Path, http: u16, site: &str) -> (u16, KillOnDrop) {
    let caddyfile = dir.join("Caddyfile");
    std::fs::write(
        &caddyfile,
        format!("{{\n    admin off\n    auto_https off\n    {ABORT_FIRST}\n}}\n{site}"),
    )
    .expect("write the Caddyfile");

    let log_path = dir.join("caddy.log");
    let log = std::fs::File::create(&log_path).expect("the Caddy log");
    let mut caddy = KillOnDrop(
        Command::new(caddy_binary().await)
            .env("XDG_DATA_HOME", dir)
            .env("XDG_CONFIG_HOME", dir)
            .args(["run", "--config"])
            .arg(&caddyfile)
            .args(["--adapter", "caddyfile"])
            .stdout(Stdio::null())
            .stderr(log)
            .spawn()
            .expect("Caddy must start"),
    );
    let deadline = Instant::now() + Duration::from_secs(20);
    while std::net::TcpStream::connect(("127.0.0.1", http)).is_err() {
        if let Some(status) = caddy.0.try_wait().unwrap() {
            panic!(
                "Caddy exited with {status}:\n{}",
                std::fs::read_to_string(&log_path).unwrap_or_default()
            );
        }
        assert!(Instant::now() < deadline, "Caddy must listen within 20 s");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    (http, caddy)
}

/// The status and body `path` answers, sent as written: no client-side
/// normalization of dot segments or escapes.
async fn get(port: u16, path: &str) -> (u16, String) {
    let mut stream = TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connect");
    stream
        .write_all(
            format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n")
                .as_bytes(),
        )
        .await
        .expect("send the request");
    let mut response = Vec::new();
    stream
        .read_to_end(&mut response)
        .await
        .expect("read the response");
    let response = String::from_utf8_lossy(&response).into_owned();
    let status = response
        .split(' ')
        .nth(1)
        .and_then(|code| code.parse().ok())
        .unwrap_or_else(|| panic!("an HTTP status in {response:?}"));
    let body = response
        .split_once("\r\n\r\n")
        .map(|(_, body)| body.to_string())
        .unwrap_or_default();
    (status, body)
}

fn write(root: &Path, file: &str, content: &str) {
    let path = root.join(file);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

/// The secrets every case plants and none may serve.
fn plant_secrets(root: &Path) {
    write(root, ".env", "APP_KEY=planted-secret");
    write(root, ".git/config", "planted-secret");
}

fn assert_refused(port_body: (u16, String), path: &str) {
    let (status, body) = port_body;
    assert_eq!(status, 404, "{path} must be refused, answered {body:?}");
    assert!(!body.contains("planted-secret"), "{path} leaked {body:?}");
}

/// The address of this computer on its network, `None` without one. Connecting
/// a datagram socket picks the route and sends nothing.
fn network_address() -> Option<std::net::IpAddr> {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("192.0.2.1:9").ok()?;
    let address = socket.local_addr().ok()?.ip();
    (!address.is_loopback()).then_some(address)
}

/// The Proxy local listens on every address, and its sites answer this
/// computer only.
#[tokio::test]
#[ignore = "runs a real Caddy"]
async fn a_site_answers_no_other_computer() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("shop");
    write(&root, "public/index.php", "<?php");
    write(&root, "public/app.css", "body{}");
    let (port, _caddy) = serve_on("", dir.path(), &root).await;
    let elsewhere = network_address().expect("a network address");

    for path in ["/", "/app.css", "/.env"] {
        assert_ne!(get(port, path).await.0, 0, "control");
        let mut stream = TcpStream::connect((elsewhere, port))
            .await
            .expect("connect");
        stream
            .write_all(
                format!("GET {path} HTTP/1.1\r\nHost: shop\r\nConnection: close\r\n\r\n")
                    .as_bytes(),
            )
            .await
            .expect("send the request");
        let mut answer = Vec::new();
        // Windows reports the cut connection as an error, the others as an end.
        let _ = stream.read_to_end(&mut answer).await;
        assert_eq!(String::from_utf8_lossy(&answer), "", "{path}");
    }
}

/// A project with no PHP entry point, a Laravel Rust one here, serves none of
/// its source tree, whatever the spelling of the path.
#[tokio::test]
#[ignore = "runs a real Caddy"]
async fn a_project_without_php_entry_point_serves_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("rust app");
    plant_secrets(&root);
    write(
        &root,
        "Cargo.toml",
        "[dependencies]\nlaravel-rust = \"0.3\"\n# planted-secret",
    );
    write(&root, "src/main.rs", "// planted-secret");
    let (port, _caddy) = serve(dir.path(), &root).await;

    for path in [
        "/.env",
        "/%2eenv",
        "/src/../.env",
        "/.git/config",
        "/Cargo.toml",
        "/src/main.rs",
        "/",
    ] {
        assert_refused(get(port, path).await, path);
    }
}

/// A Laravel project serves `public/` and runs `public/index.php` for every
/// other path: nothing above `public/` is reachable.
#[tokio::test]
#[ignore = "runs a real Caddy"]
async fn a_laravel_project_serves_its_public_directory_only() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("shop");
    plant_secrets(&root);
    write(&root, "public/index.php", "<?php");
    write(&root, "public/build/app.css", "body{}");
    write(&root, "composer.json", "{\"planted-secret\": true}");
    let (port, _caddy) = serve(dir.path(), &root).await;

    let front = format!("php:{}", root.join("public").join("index.php").display());
    assert_eq!(get(port, "/").await, (200, front.clone()));
    assert_eq!(get(port, "/orders/12").await, (200, front.clone()));
    assert_eq!(get(port, "/build/app.css").await, (200, "body{}".into()));
    assert_eq!(get(port, "/composer.json").await, (200, front.clone()));
    for path in ["/.env", "/%2eenv", "/public/../.env", "/.git/config"] {
        assert_refused(get(port, path).await, path);
    }
}

/// A classic PHP project, `index.php` at its root, keeps its root as the web
/// root, its dotfiles refused but `/.well-known/` served.
#[tokio::test]
#[ignore = "runs a real Caddy"]
async fn a_classic_php_project_serves_its_root_but_no_dotfile() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("blog");
    plant_secrets(&root);
    write(&root, "index.php", "<?php");
    write(&root, "admin/index.php", "<?php");
    write(&root, "style.css", "p{}");
    write(&root, ".well-known/security.txt", "Contact: a@b.c");
    write(&root, ".well-known/.env", "planted-secret");
    write(&root, ".well-known/acme/.git/config", "planted-secret");
    let (port, _caddy) = serve(dir.path(), &root).await;

    let front = format!("php:{}", root.join("index.php").display());
    assert_eq!(get(port, "/").await, (200, front.clone()));
    // Caddy 2.11.9 restores PHP directory indexes for trailing-slash URLs.
    let admin = format!("php:{}", root.join("admin").join("index.php").display());
    assert_eq!(get(port, "/admin/").await, (200, admin));
    assert_eq!(get(port, "/style.css").await, (200, "p{}".into()));
    assert_eq!(
        get(port, "/.well-known/security.txt").await,
        (200, "Contact: a@b.c".into())
    );
    for path in [
        "/.env",
        "/%2eenv",
        "/.git/config",
        "/.well-known/.env",
        "/.well-known/acme/.git/config",
    ] {
        assert_refused(get(port, path).await, path);
    }
}

#[tokio::test]
#[ignore = "Requires the pinned Caddy release"]
async fn waiting_page_separates_local_output_from_tunnel_and_releases_ready_upstream() {
    use crate::domain::projects::processes::Status;
    use crate::domain::projects::processes::waiting::Pages;
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("projects")).unwrap();
    let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = upstream.local_addr().unwrap().port();
    let pages = Pages::project_at(dir.path(), "shop", Some(port)).unwrap();
    let local = free_port();
    let public = free_port();
    let site = |http, tunnel| {
        format!(
            "http://127.0.0.1:{http} {{\n{}\n}}\n",
            super::caddyfile::waiting_proxy(&pages, Some(port), tunnel)
        )
    };
    std::fs::write(
        dir.path().join("projects/shop"),
        site(local, false) + &site(public, true),
    )
    .unwrap();
    let (_, _caddy) = serve_site(dir.path(), local, "import projects/*\n").await;
    let (code, body) = get(local, "/").await;
    assert_eq!(code, 502);
    assert!(body.contains("Not started") && body.contains("refresh"));
    pages
        .publish(Some(&Status::Starting), &["<script>secret</script>".into()])
        .unwrap();
    let (_, body) = get(local, "/assets/app.js").await;
    assert!(body.contains("Compiling") && body.contains("&lt;script&gt;secret"));
    let (_, body) = get(public, "/local.html").await;
    assert!(body.contains("Compiling") && !body.contains("secret"));
    pages
        .publish(
            Some(&Status::Exited {
                reason: "secret".into(),
            }),
            &[],
        )
        .unwrap();
    let (_, body) = get(public, "/").await;
    assert!(body.contains("Stopped") && !body.contains("secret"));
    pages.publish(Some(&Status::Running), &[]).unwrap();
    tokio::spawn(async move {
        let (mut client, _) = upstream.accept().await.unwrap();
        use tokio::io::{AsyncBufReadExt, BufReader};
        let mut lines = BufReader::new(&mut client).lines();
        while lines
            .next_line()
            .await
            .unwrap()
            .is_some_and(|line| !line.is_empty())
        {}
        client
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
            .await
            .unwrap();
    });
    assert_eq!(get(public, "/").await, (200, "ok".into()));
}

#[tokio::test]
#[ignore = "runs a real Caddy"]
async fn a_browser_reaches_a_site_through_the_localhost_it_announces() {
    // What Safari sends once a site announced `localhost`: the certificate is
    // asked for `localhost`, the request names the site.
    use super::caddyfile::{NativeTargets, ServerCertificate, build_main_caddyfile_content};
    use crate::infra::http::reqwest;
    use crate::infra::paths;
    let dir = tempfile::tempdir().unwrap();
    paths::init_test_app_data_dir(tempfile::tempdir().unwrap().keep());
    super::pki::ensure_certs_generated().unwrap();
    let cert = paths::server_cert_path().unwrap();
    let key = paths::server_key_path().unwrap();
    let main = build_main_caddyfile_content(
        "root.crt",
        "root.key",
        &ServerCertificate {
            cert: &cert.to_string_lossy(),
            key: &key.to_string_lossy(),
        },
        &NativeTargets {
            phpinfo_dir: "phpinfo",
            php_address: "127.0.0.1:9",
        },
        "",
        "admin.sock",
    );
    let https = free_port();
    let (_, fallback) = main.split_once("\nhttps://*.dev.localhost").unwrap();
    let (fallback, _) = fallback.split_once("\n}\n").unwrap();
    let site = format!(
        "https://*.dev.localhost{fallback}\n}}\nhttps://shop.dev.localhost {{\n    respond \"the shop\"\n}}\n"
    )
    .replace(".localhost,", &format!(".localhost:{https},"))
    .replace("localhost {", &format!("localhost:{https} {{"));
    let (_, _caddy) = serve_site(dir.path(), https, &site).await;

    let ca = std::fs::read(paths::ca_cert_path().unwrap()).unwrap();
    let client = reqwest::Client::builder()
        .no_proxy()
        // Over HTTP/2 this client would name localhost, and not the site.
        .http1_only()
        .add_root_certificate(reqwest::Certificate::from_pem(&ca).unwrap())
        .resolve("localhost", ([127, 0, 0, 1], 0).into())
        .build()
        .unwrap();
    let body = client
        .get(format!("https://localhost:{https}/"))
        .header("Host", format!("shop.dev.localhost:{https}"))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert_eq!(body, "the shop");
}
