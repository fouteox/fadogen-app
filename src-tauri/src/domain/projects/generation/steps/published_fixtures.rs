//! The fixture cache the opt-in benches of the generation share: published
//! builds fetched the way the app fetches them, checked against the checksum
//! their metadata carries, and kept under `src-tauri/.fixtures`.

use crate::domain::services::singleton::ServiceMetadata;
use crate::infra::{
    DOWNLOAD_TIMEOUT, binary_download_url, create_download_client, extract_archive,
};
use sha2::{Digest, Sha256};
use std::path::PathBuf;

/// The one directory a bench leaves behind, ignored by git and cached by CI.
pub fn fixture_cache() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(".fixtures")
}

/// Puts a published build on disk without anyone installing anything: the
/// archive and the checksum are the app's own, so the qualification runs the
/// build a user would get. `expected_entry` is a file the archive must carry
/// at its root, and doubles as the cache hit.
///
/// The result is cached under `src-tauri/.fixtures`, keyed by version, so a
/// second run and a CI with a warm cache pay no download. Each call extracts
/// in a directory of its own and renames the result into place, so two tests
/// fetching at once, in one process or in two, cannot publish half a build.
pub async fn cached_archive(
    service: &str,
    metadata: ServiceMetadata,
    expected_entry: &str,
) -> PathBuf {
    let cache = fixture_cache();
    let install = cache.join(format!("{service}-{}", metadata.latest));
    let entry = install.join(expected_entry);
    if entry.exists() {
        return install;
    }

    std::fs::create_dir_all(&cache).expect("the fixture cache directory");
    let archive_url = binary_download_url(&metadata.filename);
    let client = create_download_client(DOWNLOAD_TIMEOUT).expect("a download client");
    let bytes = client
        .get(&archive_url)
        .send()
        .await
        .unwrap_or_else(|e| panic!("{archive_url} must be reachable: {e}"))
        .error_for_status()
        .unwrap_or_else(|e| panic!("{archive_url} must be served: {e}"))
        .bytes()
        .await
        .expect("the archive body");
    assert_eq!(
        hex::encode(Sha256::digest(&bytes)),
        metadata.sha256,
        "the {service} archive must match the checksum its metadata publishes"
    );

    let staging = tempfile::tempdir_in(&cache).expect("a staging directory");
    let archive = staging.path().join("archive.tar.gz");
    std::fs::write(&archive, &bytes).expect("the downloaded archive");
    let extracted = extract_archive(&archive, staging.path(), "extracted", false)
        .expect("the archive must extract");
    if let Err(e) = std::fs::rename(&extracted, &install) {
        // Another test published the same version first.
        assert!(entry.exists(), "the {service} build must be published: {e}");
    }
    assert!(
        entry.exists(),
        "the {service} archive must carry {expected_entry} at its root"
    );
    install
}

/// The PHP CLI of a version, from the metadata the app's own PHP download
/// reads. The PHP published for Windows is a zip, which [`cached_archive`]
/// does not read, so only the macOS and Linux benches run it.
pub async fn published_php_cli(version: &str) -> PathBuf {
    crate::infra::paths::init_fixture_app_data_dir();
    let versions = crate::domain::services::php::download::fetch_metadata()
        .await
        .expect("the PHP metadata must be reachable");
    let published = versions
        .get(version)
        .unwrap_or_else(|| panic!("PHP {version} must be published for this platform"));
    let metadata = ServiceMetadata {
        latest: published.latest.clone(),
        sha256: published.sha256.clone(),
        filename: published.filename.clone(),
    };
    let binary = cached_archive("php", metadata, "php-cli")
        .await
        .join("php-cli");
    crate::infra::set_executable(&binary).expect("the PHP CLI must be executable");
    binary
}

/// The directory of the FrankenPHP the app pairs with a PHP version, its
/// binary at the root. Published as a zip for Windows, like the PHP CLI.
pub async fn published_frankenphp(version: &str) -> PathBuf {
    crate::infra::paths::init_fixture_app_data_dir();
    let published = crate::domain::services::php::frankenphp::published_release(version)
        .await
        .expect("the FrankenPHP metadata must be reachable");
    let metadata = ServiceMetadata {
        latest: published.latest,
        sha256: published.sha256,
        filename: published.filename,
    };
    let directory = cached_archive("frankenphp", metadata, "frankenphp").await;
    crate::infra::set_executable(&directory.join("frankenphp"))
        .expect("FrankenPHP must be executable");
    directory
}
