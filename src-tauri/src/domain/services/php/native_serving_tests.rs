//! The bench of the PHP that serves the native projects: the build
//! binaries.fadogen.app publishes for this host is installed and started the
//! way the app does, PHP-FPM on macOS and Linux and php-cgi on Windows, then
//! answers FastCGI requests as the Proxy local sends them.

use super::download::{extract_archive, fetch_metadata};
use super::manager::{start_fpm_internal, stop_all_fpm_internal};
use super::service::fpm_port;
use crate::infra::{DOWNLOAD_TIMEOUT, binary_download_url, create_download_client, paths};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const VERSION: &str = "8.4";

/// The published archive under its own name, which carries its digest: one
/// already in the cache is the same build.
async fn published_archive() -> PathBuf {
    let versions = fetch_metadata()
        .await
        .expect("the PHP metadata must be reachable");
    let published = &versions[VERSION];
    // The fixture cache of the other opt-in benches, ignored by git.
    let cache = Path::new(env!("CARGO_MANIFEST_DIR")).join(".fixtures");
    let archive = cache.join(&published.filename);
    if !archive.exists() {
        let url = binary_download_url(&published.filename);
        let bytes = create_download_client(DOWNLOAD_TIMEOUT)
            .expect("a download client")
            .get(&url)
            .send()
            .await
            .and_then(|response| response.error_for_status())
            .unwrap_or_else(|e| panic!("{url} must be served: {e}"))
            .bytes()
            .await
            .expect("the archive body");
        assert_eq!(
            hex::encode(Sha256::digest(&bytes)),
            published.sha256,
            "{url}"
        );
        std::fs::create_dir_all(&cache).expect("the fixture cache directory");
        std::fs::write(&archive, &bytes).expect("the archive on disk");
    }
    archive
}

/// The `php` the shims directory answers with, in place of the app's own.
fn write_php_shim(php_cli: &Path) {
    let shims = paths::shims_dir().unwrap();
    std::fs::create_dir_all(&shims).unwrap();
    let (name, script) = if cfg!(windows) {
        ("php.cmd", format!("@\"{}\" %*\r\n", php_cli.display()))
    } else {
        (
            "php",
            format!("#!/bin/sh\nexec '{}' \"$@\"\n", php_cli.display()),
        )
    };
    let shim = shims.join(name);
    std::fs::write(&shim, script).unwrap();
    crate::infra::set_executable(&shim).unwrap();
}

fn record(kind: u8, content: &[u8]) -> Vec<u8> {
    let length = u16::try_from(content.len()).unwrap().to_be_bytes();
    let mut record = vec![1, kind, 0, 1, length[0], length[1], 0, 0];
    record.extend_from_slice(content);
    record
}

/// The body `script` answers to one GET request.
fn request(script: &Path) -> Result<String, String> {
    let mut params = Vec::new();
    for (name, value) in [
        ("SCRIPT_FILENAME", script.to_str().unwrap()),
        ("REQUEST_METHOD", "GET"),
        ("GATEWAY_INTERFACE", "CGI/1.1"),
        ("REDIRECT_STATUS", "200"),
    ] {
        params.push(u8::try_from(name.len()).unwrap());
        params.extend((u32::try_from(value.len()).unwrap() | 1 << 31).to_be_bytes());
        params.extend_from_slice(name.as_bytes());
        params.extend_from_slice(value.as_bytes());
    }
    let mut stream =
        TcpStream::connect(("127.0.0.1", fpm_port(VERSION).unwrap())).map_err(|e| e.to_string())?;
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    // A responder that closes the connection once it answered.
    let mut sent = record(1, &[0, 1, 0, 0, 0, 0, 0, 0]);
    sent.extend(record(4, &params));
    sent.extend(record(4, &[]));
    sent.extend(record(5, &[]));
    stream.write_all(&sent).map_err(|e| e.to_string())?;

    let mut output = Vec::new();
    loop {
        let mut header = [0u8; 8];
        stream.read_exact(&mut header).map_err(|e| e.to_string())?;
        let length = usize::from(u16::from_be_bytes([header[4], header[5]]));
        let mut content = vec![0u8; length + usize::from(header[6])];
        stream.read_exact(&mut content).map_err(|e| e.to_string())?;
        match header[1] {
            6 => output.extend_from_slice(&content[..length]),
            3 => break,
            _ => {}
        }
    }
    let output = String::from_utf8_lossy(&output).into_owned();
    output
        .split_once("\r\n\r\n")
        .map(|(_, body)| body.to_string())
        .ok_or(output)
}

#[tokio::test]
#[ignore = "downloads the published PHP and starts it"]
async fn the_published_php_serves_requests_with_its_own_version_and_in_parallel() {
    let dir = tempfile::tempdir().unwrap();
    paths::init_test_app_data_dir(dir.path().join("app data"));
    extract_archive(&published_archive().await, &paths::bin_dir().unwrap()).unwrap();
    let php_cli = paths::php_binary_path(VERSION, "cli").unwrap();
    write_php_shim(&php_cli);
    let script = |name: &str, code: &str| {
        let path = dir.path().join(name);
        std::fs::write(&path, format!("<?php {code}")).unwrap();
        path
    };

    let running = std::sync::Arc::default();
    start_fpm_internal(VERSION, std::sync::Arc::clone(&running))
        .await
        .expect("the published PHP must start");

    // What a request starts, by the name `php` or as Symfony finds it, is the
    // PHP that serves it, with the same ini files.
    let probe = script(
        "probe.php",
        r#"echo json_encode([
            'version' => PHP_VERSION,
            'child' => trim((string) shell_exec('php -r "echo PHP_VERSION;"')),
            'binary' => getenv('PHP_BINARY'),
            'scan' => getenv('PHP_INI_SCAN_DIR'),
        ]);"#,
    );
    let answer = request(&probe).unwrap();
    let probed: serde_json::Value = serde_json::from_str(&answer).expect(&answer);
    let config_dir = paths::php_config_dir(VERSION).unwrap();
    let (_, scan) = paths::php_ini_env(&config_dir)
        .into_iter()
        .find(|(name, _)| *name == "PHP_INI_SCAN_DIR")
        .unwrap();
    assert_eq!(probed["child"], probed["version"], "{probed}");
    assert_eq!(probed["binary"], php_cli.to_str().unwrap());
    assert_eq!(probed["scan"], scan.to_str().unwrap());

    // A page and the requests it makes are served at the same time.
    let slow = script("slow.php", "usleep(1000000); echo 'done';");
    let started = Instant::now();
    let parallel: Vec<_> = (0..2)
        .map(|_| {
            let slow = slow.clone();
            std::thread::spawn(move || request(&slow))
        })
        .collect();
    for answer in parallel {
        assert_eq!(answer.join().unwrap().as_deref(), Ok("done"));
    }
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_millis(1900),
        "two requests of one second each took {elapsed:?}"
    );

    // Each of the five workers ends after 500 requests, and another takes its
    // place.
    let quick = script("quick.php", "echo 'ok';");
    for served in 0..2600 {
        assert_eq!(
            request(&quick).as_deref(),
            Ok("ok"),
            "after {served} requests"
        );
    }
    stop_all_fpm_internal(running).await;
    assert!(
        request(&quick).is_err(),
        "a worker went on after its PHP was stopped"
    );
}
