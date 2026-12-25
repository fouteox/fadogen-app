//! The FrankenPHP of a PHP version against a local fake of binaries.fadogen.app.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use flate2::Compression;
use flate2::write::GzEncoder;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::*;
use crate::infra::catalogue::test_support::Publisher;

/// A fake of binaries.fadogen.app: the files it serves, and the paths every
/// request asked for, in order.
#[derive(Clone, Default)]
struct FakeBinaries {
    files: Arc<Mutex<HashMap<String, Vec<u8>>>>,
    requests: Arc<Mutex<Vec<String>>>,
    publisher: Publisher,
}

impl FakeBinaries {
    async fn start(&self) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let fake = self.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    return;
                };
                let fake = fake.clone();
                tokio::spawn(async move {
                    let mut request = Vec::new();
                    let mut buffer = [0u8; 1024];
                    while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                        match stream.read(&mut buffer).await {
                            Ok(0) | Err(_) => return,
                            Ok(read) => request.extend_from_slice(&buffer[..read]),
                        }
                    }
                    let line = String::from_utf8_lossy(&request).into_owned();
                    let path = line.split_whitespace().nth(1).unwrap_or("").to_string();
                    fake.requests.lock().unwrap().push(path.clone());
                    let body = fake.files.lock().unwrap().get(&path).cloned();
                    let head = match &body {
                        Some(body) => format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        ),
                        None => {
                            "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                                .to_string()
                        }
                    };
                    let _ = stream.write_all(head.as_bytes()).await;
                    if let Some(body) = body {
                        let _ = stream.write_all(&body).await;
                    }
                    let _ = stream.shutdown().await;
                });
            }
        });
        format!("http://{address}")
    }

    fn serve(&self, path: &str, body: Vec<u8>) {
        self.files.lock().unwrap().insert(path.to_string(), body);
    }

    /// Publishes `archive` as the FrankenPHP of PHP 8.5, under `digest`.
    fn publish(&self, archive: &[u8], digest: &str) -> String {
        let filename = format!("frankenphp-8.5.10-{digest}-linux-x86_64.tar.gz");
        self.serve(&format!("/{filename}"), archive.to_vec());
        let catalogue = serde_json::json!({
            "8.5": {
                "latest": "8.5.10",
                "filename": filename,
                "sha256": digest,
                "deps": "d".repeat(64),
                "frankenphp": "1.14.1",
                "modules": ["core", "standard"],
            }
        });
        self.serve(
            CATALOGUE,
            self.publisher
                .seal("frankenphp-linux-x86_64", 1, &catalogue),
        );
        format!("/{filename}")
    }

    /// This server as the app reads it, `root` holding what the app keeps.
    fn source<'a>(&self, base_url: &'a str, root: &Path) -> Source<'a> {
        Source {
            base_url,
            catalogues: self.publisher.catalogues(base_url, root),
            catalogue: "frankenphp-linux-x86_64".into(),
        }
    }

    fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}

const CATALOGUE: &str = "/signed/metadata-frankenphp-linux-x86_64.json";

fn emitter() -> EventEmitter {
    Arc::new(|_: &str, _: serde_json::Value| {})
}

/// The thread-safe Xdebug of a package, relative to the installed directory.
const XDEBUG: &str = if cfg!(windows) {
    "ext/php_xdebug.dll"
} else {
    "extensions/xdebug.so"
};

/// A FrankenPHP package of the platform as fadogen-binaries lays it out,
/// whose binary holds `binary`.
fn package(binary: &[u8]) -> Vec<u8> {
    if cfg!(windows) {
        windows_package(binary)
    } else {
        unix_package(binary)
    }
}

/// The tar.gz of macOS and Linux.
fn unix_package(binary: &[u8]) -> Vec<u8> {
    let mut builder = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
    for (name, contents, mode) in [
        (format!("./{BINARY}"), binary, 0o755),
        (
            "./extensions/xdebug.so".into(),
            b"zts xdebug".as_slice(),
            0o644,
        ),
        (
            "./license/php_0.txt".into(),
            b"PHP License".as_slice(),
            0o644,
        ),
        (
            "./license/go/golang.org/x/net@v0.50.0/LICENSE".into(),
            b"BSD".as_slice(),
            0o644,
        ),
        ("./PROVENANCE.json".into(), b"{}".as_slice(), 0o644),
    ] {
        let mut header = tar::Header::new_gnu();
        header.set_size(contents.len() as u64);
        header.set_mode(mode);
        header.set_cksum();
        builder.append_data(&mut header, name, contents).unwrap();
    }
    builder.into_inner().unwrap().finish().unwrap()
}

/// The zip of Windows: the binary at the root of the thread-safe PHP tree.
fn windows_package(binary: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, contents) in [
        (BINARY, binary),
        ("php8ts.dll", b"thread-safe PHP".as_slice()),
        ("ext/php_xdebug.dll", b"zts xdebug".as_slice()),
        ("license/php_0.txt", b"PHP License".as_slice()),
        (
            "license/go/golang.org/x/net@v0.50.0/LICENSE",
            b"BSD".as_slice(),
        ),
        ("PROVENANCE.json", b"{}".as_slice()),
    ] {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(contents).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn sha256(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// The directory of an installed PHP 8.5, with its configuration.
fn installed_php(root: &Path) -> PathBuf {
    let version_dir = root.join("php85");
    std::fs::create_dir_all(version_dir.join("conf.d")).unwrap();
    std::fs::write(version_dir.join("php-cli"), b"cli").unwrap();
    std::fs::write(version_dir.join("php.ini"), b"memory_limit = 256M").unwrap();
    version_dir
}

/// What the version directory holds, besides PHP itself.
fn leftovers(version_dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(version_dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| !["conf.d", "php-cli", "php.ini"].contains(&name.as_str()))
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn the_first_call_installs_the_frankenphp_of_the_catalogue() {
    let fake = FakeBinaries::default();
    let archive = package(b"frankenphp 1.14.1");
    let path = fake.publish(&archive, &sha256(&archive));
    let base_url = fake.start().await;
    let root = tempfile::tempdir().unwrap();
    let source = fake.source(&base_url, root.path());
    let version_dir = installed_php(root.path());

    let binary = ensure_in(&source, &emitter(), "8.5", &version_dir)
        .await
        .unwrap();

    assert_eq!(binary, version_dir.join("frankenphp").join(BINARY));
    assert_eq!(std::fs::read(&binary).unwrap(), b"frankenphp 1.14.1");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&binary).unwrap().permissions().mode();
        assert_eq!(mode & 0o111, 0o111, "the binary must be executable");
    }
    let directory = version_dir.join("frankenphp");
    assert_eq!(
        std::fs::read(directory.join(XDEBUG)).unwrap(),
        b"zts xdebug"
    );
    assert_eq!(
        extension_dir(&directory),
        directory.join(XDEBUG).parent().unwrap()
    );
    assert_eq!(
        std::fs::read(directory.join("license/php_0.txt")).unwrap(),
        b"PHP License"
    );
    assert!(
        directory
            .join("license/go/golang.org/x/net@v0.50.0/LICENSE")
            .is_file()
    );
    // The Windows tree is kept whole, the PHP its binary links included.
    assert_eq!(directory.join("PROVENANCE.json").exists(), cfg!(windows));
    assert_eq!(directory.join("php8ts.dll").exists(), cfg!(windows));
    assert_eq!(leftovers(&version_dir), ["frankenphp"]);
    assert_eq!(fake.requests(), [CATALOGUE.to_string(), path]);
    assert!(is_installed_in(&version_dir));
}

#[tokio::test]
async fn an_installed_frankenphp_is_used_without_the_catalogue() {
    // A native Octane server must start offline once its FrankenPHP is
    // there: only the update of the version reads the catalogue again.
    let fake = FakeBinaries::default();
    let archive = package(b"frankenphp 1.14.1");
    let path = fake.publish(&archive, &sha256(&archive));
    let base_url = fake.start().await;
    let root = tempfile::tempdir().unwrap();
    let source = fake.source(&base_url, root.path());
    let version_dir = installed_php(root.path());
    ensure_in(&source, &emitter(), "8.5", &version_dir)
        .await
        .unwrap();
    fake.serve(CATALOGUE, b"unreachable".to_vec());

    let binary = ensure_in(&source, &emitter(), "8.5", &version_dir)
        .await
        .unwrap();

    assert_eq!(binary, version_dir.join("frankenphp").join(BINARY));
    assert_eq!(fake.requests(), [CATALOGUE.to_string(), path]);
}

#[tokio::test]
async fn a_refresh_that_matches_the_catalogue_leaves_the_install_as_is() {
    let fake = FakeBinaries::default();
    let archive = package(b"frankenphp 1.14.1");
    let path = fake.publish(&archive, &sha256(&archive));
    let base_url = fake.start().await;
    let root = tempfile::tempdir().unwrap();
    let source = fake.source(&base_url, root.path());
    let version_dir = installed_php(root.path());
    ensure_in(&source, &emitter(), "8.5", &version_dir)
        .await
        .unwrap();
    let marker = extension_dir(&version_dir.join("frankenphp")).join("marker");
    std::fs::write(&marker, b"untouched").unwrap();

    refresh_in(&source, &emitter(), "8.5", &version_dir)
        .await
        .unwrap();

    assert!(
        marker.is_file(),
        "a matching install is not extracted again"
    );
    assert_eq!(
        fake.requests(),
        [CATALOGUE.to_string(), path, CATALOGUE.to_string()]
    );
}

#[tokio::test]
async fn a_refresh_installs_a_frankenphp_that_is_missing() {
    let fake = FakeBinaries::default();
    let archive = package(b"frankenphp 1.14.1");
    fake.publish(&archive, &sha256(&archive));
    let base_url = fake.start().await;
    let root = tempfile::tempdir().unwrap();
    let source = fake.source(&base_url, root.path());
    let version_dir = installed_php(root.path());

    refresh_in(&source, &emitter(), "8.5", &version_dir)
        .await
        .unwrap();

    assert!(is_installed_in(&version_dir));
}

#[tokio::test]
async fn a_digest_mismatch_is_refused_and_leaves_nothing_behind() {
    let fake = FakeBinaries::default();
    let archive = package(b"tampered");
    fake.publish(&archive, &"0".repeat(64));
    let base_url = fake.start().await;
    let root = tempfile::tempdir().unwrap();
    let source = fake.source(&base_url, root.path());
    let version_dir = installed_php(root.path());

    let error = ensure_in(&source, &emitter(), "8.5", &version_dir)
        .await
        .unwrap_err();

    assert!(
        matches!(&error, ServiceError::FrankenphpDigestMismatch { version } if version == "8.5"),
        "{error:?}"
    );
    assert!(
        leftovers(&version_dir).is_empty(),
        "{:?}",
        leftovers(&version_dir)
    );
    assert!(!is_installed_in(&version_dir));
}

#[tokio::test]
async fn a_failed_refresh_keeps_the_installed_frankenphp() {
    let fake = FakeBinaries::default();
    let archive = package(b"frankenphp 1.14.1");
    fake.publish(&archive, &sha256(&archive));
    let base_url = fake.start().await;
    let root = tempfile::tempdir().unwrap();
    let source = fake.source(&base_url, root.path());
    let version_dir = installed_php(root.path());
    ensure_in(&source, &emitter(), "8.5", &version_dir)
        .await
        .unwrap();

    let newer = package(b"frankenphp 1.15.0");
    fake.publish(&newer, &sha256(b"another archive"));
    let error = refresh_in(&source, &emitter(), "8.5", &version_dir)
        .await
        .unwrap_err();

    assert!(matches!(
        error,
        ServiceError::FrankenphpDigestMismatch { .. }
    ));
    assert_eq!(
        std::fs::read(version_dir.join("frankenphp").join(BINARY)).unwrap(),
        b"frankenphp 1.14.1"
    );
    assert_eq!(leftovers(&version_dir), ["frankenphp"]);
}

#[tokio::test]
async fn a_refresh_puts_a_new_catalogue_record_in_place_of_the_installed_frankenphp() {
    let fake = FakeBinaries::default();
    let archive = package(b"frankenphp 1.14.1");
    fake.publish(&archive, &sha256(&archive));
    let base_url = fake.start().await;
    let root = tempfile::tempdir().unwrap();
    let source = fake.source(&base_url, root.path());
    let version_dir = installed_php(root.path());
    ensure_in(&source, &emitter(), "8.5", &version_dir)
        .await
        .unwrap();
    let stale = extension_dir(&version_dir.join("frankenphp")).join("stale");
    std::fs::write(&stale, b"old").unwrap();

    let newer = package(b"frankenphp 1.15.0");
    let path = fake.publish(&newer, &sha256(&newer));
    refresh_in(&source, &emitter(), "8.5", &version_dir)
        .await
        .unwrap();

    let directory = version_dir.join("frankenphp");
    assert_eq!(
        std::fs::read(directory.join(BINARY)).unwrap(),
        b"frankenphp 1.15.0"
    );
    assert!(!stale.exists());
    assert_eq!(installed_archive(&directory), Some(sha256(&newer)));
    assert_eq!(fake.requests().last(), Some(&path));
    // On Windows the replaced directory went aside, and nothing ran from it.
    assert_eq!(leftovers(&version_dir), ["frankenphp"]);
}

// Windows refuses to delete the files of a program that runs: the
// FrankenPHP a native Octane server runs goes aside, whole, until it stops.
#[cfg(windows)]
#[tokio::test]
async fn a_refresh_puts_aside_a_frankenphp_that_runs() {
    let fake = FakeBinaries::default();
    let archive = package(b"frankenphp 1.14.1");
    fake.publish(&archive, &sha256(&archive));
    let base_url = fake.start().await;
    let root = tempfile::tempdir().unwrap();
    let source = fake.source(&base_url, root.path());
    let version_dir = installed_php(root.path());
    ensure_in(&source, &emitter(), "8.5", &version_dir)
        .await
        .unwrap();
    let program = version_dir.join("frankenphp/server.exe");
    std::fs::copy(r"C:\Windows\System32\PING.EXE", &program).unwrap();
    let mut running = std::process::Command::new(&program)
        .args(["-n", "120", "127.0.0.1"])
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();

    let newer = package(b"frankenphp 1.15.0");
    fake.publish(&newer, &sha256(&newer));
    let refreshed = refresh_in(&source, &emitter(), "8.5", &version_dir).await;
    let while_running = leftovers(&version_dir);
    let kept = while_running
        .get(1)
        .map(|aside| version_dir.join(aside).join("server.exe").is_file());
    running.kill().unwrap();
    running.wait().unwrap();

    refreshed.unwrap();
    assert_eq!(
        std::fs::read(version_dir.join("frankenphp").join(BINARY)).unwrap(),
        b"frankenphp 1.15.0"
    );
    assert_eq!(while_running.len(), 2, "{while_running:?}");
    assert!(
        while_running[1].starts_with("frankenphp.replaced-"),
        "{while_running:?}"
    );
    assert_eq!(kept, Some(true));
    super::super::download::remove_replaced_trees(&version_dir.join("frankenphp"));
    assert_eq!(leftovers(&version_dir), ["frankenphp"]);
}

#[tokio::test]
async fn a_branch_the_catalogue_lacks_or_an_unreachable_archive_fails_the_download() {
    let fake = FakeBinaries::default();
    let archive = package(b"frankenphp 1.14.1");
    let path = fake.publish(&archive, &sha256(&archive));
    let base_url = fake.start().await;
    let root = tempfile::tempdir().unwrap();
    let source = fake.source(&base_url, root.path());
    let version_dir = installed_php(root.path());

    let error = ensure_in(&source, &emitter(), "8.4", &version_dir)
        .await
        .unwrap_err();
    assert!(
        matches!(&error, ServiceError::FrankenphpDownloadFailed { version, .. } if version == "8.4"),
        "{error:?}"
    );

    fake.files.lock().unwrap().remove(&path);
    let error = ensure_in(&source, &emitter(), "8.5", &version_dir)
        .await
        .unwrap_err();
    assert!(
        matches!(error, ServiceError::FrankenphpDownloadFailed { .. }),
        "{error:?}"
    );
    assert!(
        leftovers(&version_dir).is_empty(),
        "{:?}",
        leftovers(&version_dir)
    );
}

#[tokio::test]
async fn a_php_version_that_is_not_installed_downloads_nothing() {
    let fake = FakeBinaries::default();
    let archive = package(b"frankenphp 1.14.1");
    fake.publish(&archive, &sha256(&archive));
    let base_url = fake.start().await;
    let root = tempfile::tempdir().unwrap();
    let source = fake.source(&base_url, root.path());

    let error = ensure_in(&source, &emitter(), "8.5", &root.path().join("php85"))
        .await
        .unwrap_err();

    assert!(
        matches!(error, ServiceError::VersionNotFound { .. }),
        "{error:?}"
    );
    assert!(fake.requests().is_empty());
    assert!(!root.path().join("php85").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn removing_the_php_version_removes_its_frankenphp_and_keeps_its_configuration() {
    let fake = FakeBinaries::default();
    let archive = package(b"frankenphp 1.14.1");
    fake.publish(&archive, &sha256(&archive));
    let base_url = fake.start().await;
    let root = tempfile::tempdir().unwrap();
    let source = fake.source(&base_url, root.path());
    let version_dir = installed_php(root.path());
    ensure_in(&source, &emitter(), "8.5", &version_dir)
        .await
        .unwrap();

    super::super::download::remove_unix_binaries(&version_dir)
        .await
        .unwrap();

    assert!(!version_dir.join("frankenphp").exists());
    assert!(!version_dir.join("php-cli").exists());
    assert!(version_dir.join("php.ini").is_file());
    assert!(version_dir.join("conf.d").is_dir());
}

#[test]
fn only_the_binary_extensions_and_notices_of_the_unix_package_are_extracted() {
    let mut builder = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
    for (name, contents) in [
        (format!("./{BINARY}"), b"binary".as_slice()),
        (format!("./bin/{BINARY}"), b"nested".as_slice()),
        ("./extensions/xdebug.so".into(), b"so".as_slice()),
        ("./extensions/readme.txt".into(), b"text".as_slice()),
        ("./other/extensions/x.so".into(), b"nested".as_slice()),
    ] {
        let mut header = tar::Header::new_gnu();
        header.set_size(contents.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        builder.append_data(&mut header, name, contents).unwrap();
    }
    let mut header = tar::Header::new_gnu();
    header.set_entry_type(tar::EntryType::Symlink);
    header.set_size(0);
    header.set_mode(0o777);
    builder
        .append_link(&mut header, "./license/elsewhere.txt", "/etc/hostname")
        .unwrap();
    let root = tempfile::tempdir().unwrap();
    let archive = root.path().join("frankenphp.tar.gz");
    std::fs::write(&archive, builder.into_inner().unwrap().finish().unwrap()).unwrap();
    let directory = root.path().join("frankenphp");

    extract_tar_gz(&archive, &directory).unwrap();

    let mut found: Vec<String> = walk(&directory);
    found.sort();
    assert_eq!(found, ["extensions/xdebug.so", BINARY]);
}

#[test]
fn the_windows_package_is_extracted_whole() {
    let root = tempfile::tempdir().unwrap();
    let archive = root.path().join("frankenphp.zip");
    std::fs::write(&archive, windows_package(b"binary")).unwrap();
    let directory = root.path().join("frankenphp");

    extract_zip(&archive, &directory).unwrap();

    let mut found: Vec<String> = walk(&directory);
    found.sort();
    let mut expected = vec![
        "PROVENANCE.json",
        BINARY,
        "ext/php_xdebug.dll",
        "license/go/golang.org/x/net@v0.50.0/LICENSE",
        "license/php_0.txt",
        "php8ts.dll",
    ];
    expected.sort_unstable();
    assert_eq!(found, expected);
}

#[test]
fn a_windows_package_without_its_binary_or_with_an_entry_outside_is_refused() {
    use std::io::Write;
    let root = tempfile::tempdir().unwrap();
    for (index, name) in ["ext/php_xdebug.dll", "../outside.dll"].iter().enumerate() {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        zip.start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"dll").unwrap();
        let archive = root.path().join(format!("frankenphp-{index}.zip"));
        std::fs::write(&archive, zip.finish().unwrap().into_inner()).unwrap();

        assert!(extract_zip(&archive, &root.path().join(format!("frankenphp-{index}"))).is_err());
    }
    assert!(!root.path().join("outside.dll").exists());
}

#[test]
fn a_unix_package_without_its_binary_is_refused() {
    let mut builder = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
    let mut header = tar::Header::new_gnu();
    header.set_size(2);
    header.set_mode(0o644);
    header.set_cksum();
    builder
        .append_data(&mut header, "./extensions/xdebug.so", b"so".as_slice())
        .unwrap();
    let root = tempfile::tempdir().unwrap();
    let archive = root.path().join("frankenphp.tar.gz");
    std::fs::write(&archive, builder.into_inner().unwrap().finish().unwrap()).unwrap();

    assert!(extract_tar_gz(&archive, &root.path().join("frankenphp")).is_err());
}

/// Every file under `directory`, relative to it.
fn walk(directory: &Path) -> Vec<String> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            for inner in walk(&path) {
                found.push(format!(
                    "{}/{inner}",
                    path.file_name().unwrap().to_string_lossy()
                ));
            }
        } else if std::fs::symlink_metadata(&path).unwrap().is_file() {
            found.push(path.file_name().unwrap().to_string_lossy().into_owned());
        } else {
            found.push(format!("link {}", path.display()));
        }
    }
    found
}

/// Whether the FrankenPHP of the version in `version_dir` is installed.
fn is_installed_in(version_dir: &Path) -> bool {
    version_dir.join("frankenphp").join(BINARY).is_file()
}
