//! Update orchestration of the singleton services, played through the real
//! Ops of Reverb, Garage and Typesense on a migrated SQLite database. Only the
//! published metadata and the installer are injected.

use std::sync::Arc;

use sqlx::SqlitePool;

use super::garage::GarageOps;
use super::reverb::ReverbOps;
use super::typesense::TypesenseOps;
use crate::domain::services::error::ServiceError;
use crate::domain::services::garage::model::GarageConfig;
use crate::domain::services::singleton::{
    self, ServiceMetadata, SingletonConfig, SingletonIdentity, SingletonOps, StandardServiceState,
    StandardSingletonConfig,
};
use crate::shared::event_emitter::EventEmitter;

const INSTALLED_VERSION: &str = "1.0.0";
const INSTALLED_SHA256: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const REPACKAGED_SHA256: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

/// A singleton whose installed row a test can write without its
/// `build_config`, which for Garage also writes a config file.
trait Installed: SingletonOps {
    fn installed() -> Self::Config;
}

impl Installed for ReverbOps {
    fn installed() -> StandardSingletonConfig {
        standard_config()
    }
}

impl Installed for TypesenseOps {
    fn installed() -> StandardSingletonConfig {
        standard_config()
    }
}

impl Installed for GarageOps {
    fn installed() -> GarageConfig {
        GarageConfig {
            version: INSTALLED_VERSION.into(),
            archive_sha256: INSTALLED_SHA256.into(),
            s3_port: 3900,
            auto_start: true,
            is_initialized: true,
            rpc_secret: "secret".into(),
            installed_at: "2026-09-27T00:00:00Z".into(),
        }
    }
}

fn standard_config() -> StandardSingletonConfig {
    StandardSingletonConfig {
        version: INSTALLED_VERSION.into(),
        archive_sha256: INSTALLED_SHA256.into(),
        port: 8080,
        auto_start: true,
        installed_at: "2026-09-27T00:00:00Z".into(),
    }
}

fn published(latest: &str, sha256: &str) -> ServiceMetadata {
    ServiceMetadata {
        latest: latest.into(),
        sha256: sha256.into(),
        filename: "singleton-test.tar.gz".into(),
    }
}

async fn installed<S: Installed>(ops: &S) -> SqlitePool {
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .unwrap();
    sqlx::migrate!().run(&pool).await.unwrap();
    ops.register(&pool, &S::installed()).await.unwrap();
    pool
}

fn silent_emitter() -> EventEmitter {
    Arc::new(|_: &str, _: serde_json::Value| {})
}

/// The version and archive checksum the database records.
async fn recorded<S: SingletonOps>(ops: &S, pool: &SqlitePool) -> (String, String) {
    let config = ops.get_config(pool).await.unwrap().unwrap();
    (
        config.version().to_string(),
        config.archive_sha256().to_string(),
    )
}

async fn a_repackaged_archive_is_offered_installed_and_recorded<S: Installed>(ops: S) {
    let pool = installed(&ops).await;
    let state = StandardServiceState::default();
    let metadata = published(INSTALLED_VERSION, REPACKAGED_SHA256);
    *state.metadata.write().await = Some(metadata.clone());

    let status = singleton::get_status(&ops, &pool, &state).await.unwrap();
    assert!(
        status.update_available,
        "{}",
        SingletonIdentity::service_id(&ops)
    );

    let mut downloaded = false;
    let updated = singleton::update_service_with(
        &ops,
        &silent_emitter(),
        &pool,
        &state,
        async { Ok(metadata) },
        async |metadata| {
            assert_eq!(metadata.sha256, REPACKAGED_SHA256);
            downloaded = true;
            Ok(())
        },
    )
    .await
    .unwrap();

    assert!(downloaded, "{}", SingletonIdentity::service_id(&ops));
    assert!(
        !updated.update_available,
        "{}",
        SingletonIdentity::service_id(&ops)
    );
    assert_eq!(
        recorded(&ops, &pool).await,
        (INSTALLED_VERSION.into(), REPACKAGED_SHA256.into()),
        "{}",
        SingletonIdentity::service_id(&ops)
    );
}

#[tokio::test]
async fn a_repackaged_archive_at_the_same_version_is_offered_installed_and_recorded() {
    a_repackaged_archive_is_offered_installed_and_recorded(ReverbOps).await;
    a_repackaged_archive_is_offered_installed_and_recorded(GarageOps).await;
    a_repackaged_archive_is_offered_installed_and_recorded(TypesenseOps).await;
}

async fn a_newer_version_is_installed_and_recorded<S: Installed>(ops: S) {
    let pool = installed(&ops).await;
    let state = StandardServiceState::default();

    let updated = singleton::update_service_with(
        &ops,
        &silent_emitter(),
        &pool,
        &state,
        async { Ok(published("1.0.1", REPACKAGED_SHA256)) },
        async |_| Ok(()),
    )
    .await
    .unwrap();

    assert!(
        !updated.update_available,
        "{}",
        SingletonIdentity::service_id(&ops)
    );
    assert_eq!(updated.latest_version.as_deref(), Some("1.0.1"));
    assert_eq!(
        recorded(&ops, &pool).await,
        ("1.0.1".into(), REPACKAGED_SHA256.into()),
        "{}",
        SingletonIdentity::service_id(&ops)
    );
}

#[tokio::test]
async fn a_newer_version_is_installed_and_recorded_with_its_archive() {
    a_newer_version_is_installed_and_recorded(ReverbOps).await;
    a_newer_version_is_installed_and_recorded(GarageOps).await;
    a_newer_version_is_installed_and_recorded(TypesenseOps).await;
}

async fn a_failed_installation_keeps_the_record<S: Installed>(ops: S) {
    let pool = installed(&ops).await;
    let state = StandardServiceState::default();

    let result = singleton::update_service_with(
        &ops,
        &silent_emitter(),
        &pool,
        &state,
        async { Ok(published("1.0.1", REPACKAGED_SHA256)) },
        async |_| Err(ServiceError::InitFailed("extraction failed".into())),
    )
    .await;

    assert!(
        matches!(result, Err(ServiceError::InitFailed(_))),
        "{}",
        SingletonIdentity::service_id(&ops)
    );
    assert_eq!(
        recorded(&ops, &pool).await,
        (INSTALLED_VERSION.into(), INSTALLED_SHA256.into()),
        "{}",
        SingletonIdentity::service_id(&ops)
    );
}

#[tokio::test]
async fn a_failed_installation_keeps_the_previous_version_and_archive() {
    a_failed_installation_keeps_the_record(ReverbOps).await;
    a_failed_installation_keeps_the_record(GarageOps).await;
    a_failed_installation_keeps_the_record(TypesenseOps).await;
}

#[cfg(unix)]
mod running {
    use super::*;
    use crate::domain::services::singleton::RunningSingleton;

    async fn track_test_process(state: &StandardServiceState) -> u32 {
        let child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let pid = child.id();
        *state.running.write().await = Some(RunningSingleton { child, pid });
        pid
    }

    /// Whether the tracked child is still the one started and alive, then
    /// reaps it.
    async fn reap_test_process(state: &StandardServiceState, pid: u32) -> bool {
        let Some(mut running) = state.running.write().await.take() else {
            return false;
        };
        let still_running = running.pid == pid && running.child.try_wait().unwrap().is_none();
        let _ = running.child.kill();
        running.child.wait().unwrap();
        still_running
    }

    async fn the_installed_archive_leaves_the_service_running<S: Installed>(ops: S) {
        let pool = installed(&ops).await;
        let state = StandardServiceState::default();
        let pid = track_test_process(&state).await;

        let result = singleton::update_service_with(
            &ops,
            &silent_emitter(),
            &pool,
            &state,
            async { Ok(published(INSTALLED_VERSION, INSTALLED_SHA256)) },
            async |_| panic!("the installed archive must not be downloaded"),
        )
        .await;
        let still_running = reap_test_process(&state, pid).await;

        assert!(
            still_running,
            "{}: the same child must remain alive and tracked",
            SingletonIdentity::service_id(&ops)
        );
        assert!(
            !result.unwrap().update_available,
            "{}",
            SingletonIdentity::service_id(&ops)
        );
        assert_eq!(
            recorded(&ops, &pool).await,
            (INSTALLED_VERSION.into(), INSTALLED_SHA256.into())
        );
    }

    #[tokio::test]
    async fn the_installed_archive_is_neither_downloaded_nor_stopped() {
        the_installed_archive_leaves_the_service_running(ReverbOps).await;
        the_installed_archive_leaves_the_service_running(GarageOps).await;
        the_installed_archive_leaves_the_service_running(TypesenseOps).await;
    }

    async fn a_metadata_failure_leaves_the_service_running<S: Installed>(ops: S) {
        let pool = installed(&ops).await;
        let state = StandardServiceState::default();
        let pid = track_test_process(&state).await;

        let result = singleton::update_service_with(
            &ops,
            &silent_emitter(),
            &pool,
            &state,
            async { Err(ServiceError::MetadataUnavailable("singleton".into())) },
            async |_| panic!("missing metadata must not start an installation"),
        )
        .await;
        let still_running = reap_test_process(&state, pid).await;

        assert!(result.is_err(), "{}", SingletonIdentity::service_id(&ops));
        assert!(
            still_running,
            "{}: the same child must remain alive and tracked",
            SingletonIdentity::service_id(&ops)
        );
    }

    #[tokio::test]
    async fn a_metadata_failure_is_resolved_before_any_stop() {
        a_metadata_failure_leaves_the_service_running(ReverbOps).await;
        a_metadata_failure_leaves_the_service_running(GarageOps).await;
        a_metadata_failure_leaves_the_service_running(TypesenseOps).await;
    }
}
