//! Opt-in qualification of the generated `.env` against the native services
//! it addresses.
//!
//! Each test fetches the service's own binary the way the app does, starts a
//! throwaway instance on free loopback ports under a temporary directory with
//! the arguments the service's manager passes, then reaches it using nothing
//! but the values the generation writes. A key or a port that disagreed with
//! the running service fails here instead of in a user's project.
//!
//! Nothing has to be installed for this to run, and nothing of an existing
//! installation is read or touched: not its binaries, not its data
//! directories, not its configuration, not its ports.
//!
//! Typesense and Garage run from a binary binaries.fadogen.app publishes per
//! platform, and it publishes neither for Windows, where a container mode pod
//! carries both as members instead, as ADR 0025 decides. Their benches live in
//! [`native_binaries`], which builds everywhere else. Reverb is a Laravel
//! application, one archive for every platform, so its bench runs on all.
//!
//! The published PHP also reads back the paths Fadogen writes into its ini
//! settings, on macOS and Linux, see [`published_php_cli`].

use super::packages::{env_value, reverb_env_values};
use super::published_fixtures::cached_archive;
#[cfg(not(windows))]
use super::published_fixtures::published_php_cli;
use crate::domain::services::mode::env_services::{Dialect, lookup};
use std::path::PathBuf;

/// The PHP version the ini bench runs.
#[cfg(not(windows))]
const PHP_VERSION: &str = "8.4";

#[cfg(not(windows))]
mod native_binaries;

/// The published Reverb application. It is a Laravel project rather than a
/// binary, so its archive is one build for every platform and its metadata
/// comes from the service's own fetch, `v` prefix stripped like the app does.
async fn published_reverb_application() -> PathBuf {
    crate::infra::paths::init_fixture_app_data_dir();
    let metadata = crate::domain::services::reverb::download::fetch_metadata()
        .await
        .expect("the Reverb metadata must be reachable");
    cached_archive("reverb", metadata, ".env").await
}

/// Fills the fixture cache without starting anything, and reports a published
/// build whose archive no longer matches the checksum its metadata carries.
///
/// A warm cache short-circuits the download, so this is a fetch on a cold one
/// and a no-op afterwards. `make fixtures` runs it, and CI relies on the same
/// cache being restored before the benches below.
#[tokio::test]
#[ignore = "downloads the published service builds"]
async fn published_service_builds_land_in_the_fixture_cache() {
    assert_eq!(
        std::env::var("FADOGEN_SERVICE_FIXTURES").as_deref(),
        Ok("1")
    );

    #[cfg(not(windows))]
    {
        native_binaries::land_in_the_fixture_cache().await;
        let php = published_php_cli(PHP_VERSION).await;
        assert!(php.exists(), "PHP must be cached at {php:?}");
    }

    let reverb = published_reverb_application().await;
    assert!(reverb.exists(), "Reverb must be cached at {reverb:?}");
}

/// The credentials a generated project announces have to be the ones the shared
/// Reverb serves, and nothing in this repository starts that server with them:
/// they travel with the published archive, in the `.env` its own Laravel
/// application reads. Typesense and Garage need no equivalent, the app passes
/// their key on the command line, so the repository is already the authority.
///
/// This reads that file out of the published build and holds the constants to
/// it, so an archive that changes its application makes a test red rather than
/// a generated project silently unable to connect.
#[tokio::test]
#[ignore = "downloads the published Reverb application"]
async fn reverb_env_matches_the_published_application() {
    assert_eq!(
        std::env::var("FADOGEN_SERVICE_FIXTURES").as_deref(),
        Ok("1")
    );

    let application = published_reverb_application().await;
    let published = std::fs::read_to_string(application.join(".env"))
        .expect("the published Reverb must carry the .env it is started with");
    let generated = reverb_env_values();

    for key in ["REVERB_APP_ID", "REVERB_APP_KEY", "REVERB_APP_SECRET"] {
        // Read through the app's own dotenv parser, which follows phpdotenv:
        // the published file is one Laravel loads, so it is read here the way
        // the server that starts on it reads it.
        let served = lookup(&published, key, Dialect::Laravel)
            .unwrap_or_else(|| panic!("the published .env must declare {key}"));
        assert_eq!(
            env_value(&generated, key),
            served,
            "the generated {key} must be the one the published Reverb serves"
        );
    }
}

/// Fadogen writes paths into PHP ini settings, in the php.ini of a version
/// and in the `php_ini` lines FrankenPHP hands to the same ini scanner,
/// through [`ini_quoted`]. Every path here holds characters that scanner
/// reads as syntax outside a quoted string, or as an escape or a variable
/// inside one, and the published PHP must read each back whole. A path need
/// not exist for that, so the Windows ones run here too.
///
/// [`ini_quoted`]: crate::domain::services::php::config::ini_quoted
#[cfg(not(windows))]
#[tokio::test]
#[ignore = "downloads the published PHP"]
async fn the_published_php_reads_each_quoted_path_back_whole() {
    use crate::domain::services::php::config::ini_quoted;
    use std::path::Path;

    assert_eq!(
        std::env::var("FADOGEN_SERVICE_FIXTURES").as_deref(),
        Ok("1")
    );

    let paths = [
        "/Users/o'brien/Library/Application Support/Fadogen/cacert.pem",
        r"C:\Users\Jean (Work) & Co!\AppData\Roaming\Fadogen\bin\php84\frankenphp\ext",
        r#"/home/a;b/c=d/e|f~g/"quoted"/${HOME}/$PATH/{$NAME}/x\y"#,
        r#"C:\escaped\"quote\\double\$dollar\"#,
    ];
    let php = published_php_cli(PHP_VERSION).await;
    let work = tempfile::tempdir().expect("a scratch directory");
    let ini: String = paths
        .iter()
        .enumerate()
        .map(|(index, path)| format!("fadogen.path{index}={}\n", ini_quoted(Path::new(path))))
        .collect();
    std::fs::write(work.path().join("php.ini"), ini).expect("the ini file");
    std::fs::write(
        work.path().join("read.php"),
        format!(
            "<?php echo json_encode(array_map(fn ($index) => get_cfg_var(\"fadogen.path$index\"), range(0, {})));",
            paths.len() - 1
        ),
    )
    .expect("the script");

    let output = std::process::Command::new(&php)
        .arg("-c")
        .arg(work.path().join("php.ini"))
        .arg(work.path().join("read.php"))
        .env_remove("PHPRC")
        .env("PHP_INI_SCAN_DIR", "")
        .output()
        .expect("the published PHP must run");
    assert!(
        output.status.success(),
        "PHP must accept the ini file: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let read: Vec<String> = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "PHP must print every value, {error}: {}",
            String::from_utf8_lossy(&output.stdout)
        )
    });
    assert_eq!(read, paths);
}
