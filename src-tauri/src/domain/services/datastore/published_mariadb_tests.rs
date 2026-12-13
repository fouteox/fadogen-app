//! The bench of the MariaDB builds binaries.fadogen.app publishes for this
//! Windows host: each major is fetched, initialized and started the way the
//! app does, and must answer the protocol greeting on its port.
//!
//! On Windows on Arm64 the catalogue serves the x64 builds, which run under
//! emulation, and MariaDB 11.8 and 12.3 abort there on the TLS key they
//! generate unless the start skips TLS. The x64 runner is the native
//! reference: the same builds start there with TLS.

use std::io::Read;
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use super::download::fetch_metadata;
use super::init::init_mariadb;
use super::manager::build_command;
use super::model::ServiceType;
use crate::infra::command::silent_cmd;
use crate::infra::{binary_download_url, create_download_client, extract_archive, pe};

const START_TIMEOUT: Duration = Duration::from_secs(120);

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .expect("a free loopback port")
        .port()
}

/// The server version out of the initial handshake packet: a 4 byte header,
/// the protocol version 10, then the version as a NUL-terminated string.
fn greeting_version(port: u16) -> Option<String> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).ok()?;
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .ok()?;
    let mut packet = [0u8; 128];
    let read = stream.read(&mut packet).ok()?;
    if read < 6 || packet[4] != 10 {
        return None;
    }
    let end = packet[5..read].iter().position(|b| *b == 0)? + 5;
    Some(String::from_utf8_lossy(&packet[5..end]).into_owned())
}

async fn install(root: &Path, major: &str, filename: &str, sha256: &str) -> std::path::PathBuf {
    let url = binary_download_url(filename);
    let bytes = create_download_client(600)
        .expect("a download client")
        .get(&url)
        .send()
        .await
        .and_then(|response| response.error_for_status())
        .unwrap_or_else(|e| panic!("{url} must be served: {e}"))
        .bytes()
        .await
        .expect("the archive body");
    assert_eq!(hex::encode(Sha256::digest(&bytes)), sha256, "{url}");
    let archive = root.join(filename);
    std::fs::write(&archive, &bytes).expect("the archive on disk");
    // The app extracts the archive's root directory under the major.
    extract_archive(&archive, root, major, true).expect("the archive must extract")
}

#[tokio::test]
#[ignore = "downloads and starts the published MariaDB builds"]
async fn each_published_mariadb_starts_and_answers() {
    assert_eq!(
        std::env::var("FADOGEN_SERVICE_FIXTURES").as_deref(),
        Ok("1")
    );

    let metadata = fetch_metadata().await.expect("the services metadata");
    let mut majors: Vec<_> = metadata
        .get("mariadb")
        .expect("MariaDB must be published for this platform")
        .iter()
        .collect();
    majors.sort_by(|a, b| a.0.cmp(b.0));
    assert!(!majors.is_empty());

    // Every major runs before the verdict, so one failure does not hide
    // whether the others start.
    let mut failures = Vec::new();
    for (major, published) in majors {
        let root = tempfile::tempdir().expect("a temp dir");
        let binary_dir = install(root.path(), major, &published.filename, &published.sha256).await;
        let data_dir = root.path().join("data");
        std::fs::create_dir_all(&data_dir).expect("the data dir");
        init_mariadb("MariaDB", &binary_dir, &data_dir)
            .await
            .unwrap_or_else(|e| panic!("MariaDB {major} must initialize: {e}"));

        let server = binary_dir.join(ServiceType::MariaDB.primary_executable());
        let emulated = pe::runs_emulated(&server);
        println!(
            "[bench] MariaDB {} machine {:#06x?} emulated {emulated}",
            published.latest,
            pe::machine(&server).expect("the server image")
        );

        let port = free_port();
        let config = build_command(ServiceType::MariaDB, &binary_dir, &data_dir, port, emulated);
        let log = root.path().join("server.log");
        let mut child = silent_cmd(&config.executable)
            .args(&config.args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(&log).expect("the server log"))
            .spawn()
            .expect("the server must spawn");

        let started = Instant::now();
        let version = loop {
            if let Some(version) = greeting_version(port) {
                break Some(version);
            }
            if child.try_wait().expect("the server status").is_some()
                || started.elapsed() > START_TIMEOUT
            {
                break None;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        };
        let _ = child.kill();
        let _ = child.wait();
        let output = std::fs::read_to_string(&log).unwrap_or_default();
        let Some(version) = version else {
            failures.push(format!(
                "MariaDB {} did not answer on {port}:\n{output}",
                published.latest
            ));
            continue;
        };
        println!(
            "[bench] MariaDB {} answered as {version} in {:?}",
            published.latest,
            started.elapsed()
        );
        // MariaDB 10 prefixes its version with 5.5.5- for old clients.
        if !version
            .trim_start_matches("5.5.5-")
            .starts_with(&published.latest)
        {
            failures.push(format!(
                "MariaDB {} answered as {version}",
                published.latest
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}
