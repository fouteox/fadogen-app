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

use super::packages::{env_value, reverb_env_values};
use super::published_fixtures::cached_archive;
use crate::domain::services::mode::env_services::{Dialect, lookup};
use std::path::PathBuf;

#[cfg(not(windows))]
mod native_binaries;

/// The published Reverb application. It is a Laravel project rather than a
/// binary, so its archive is one build for every platform and its metadata
/// comes from the service's own fetch, `v` prefix stripped like the app does.
async fn published_reverb_application() -> PathBuf {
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
    native_binaries::land_in_the_fixture_cache().await;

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
