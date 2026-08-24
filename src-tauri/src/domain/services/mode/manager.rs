//! Mode switching logic.

use log::info;
use sqlx::SqlitePool;
use tokio::sync::RwLock;

use crate::domain::services::caddy::RunningCaddy;
use crate::domain::services::cloudflared;
use crate::domain::services::core::port_check;
use crate::domain::services::core::process::stop_service;
use crate::domain::services::error::Result;
use crate::domain::services::mailpit::{MAILPIT_SMTP_PORT, MAILPIT_UI_PORT};
use crate::domain::services::{datastore, garage, mailpit, php, reverb, typesense};
use crate::domain::settings::DevMode;
use crate::domain::settings::repository::{get_dev_mode, update_dev_mode};
use crate::infra::podman::PodmanPort;
use crate::shared::constants::events;
use crate::shared::event_emitter::EventEmitter;
use crate::shared::events as typed_events;

use super::engine::{self, Platform};
use super::model::{ModeStatus, ModeSwitchSteps, NativeStopHandles};

/// How long the switch waits for the OS to release the Mailpit ports after the
/// native Mailpit stopped, before the Container mode publishes them.
const MAILPIT_PORT_RELEASE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// Gets the current mode from settings.
///
/// A DB read failure is logged (not silently swallowed) before falling back to
/// the default, so a broken read does not pass unnoticed as a genuine Native mode.
pub async fn get_current_mode(pool: &SqlitePool) -> DevMode {
    match get_dev_mode(pool).await {
        Ok(mode) => mode,
        Err(e) => {
            log::warn!("[Mode] Failed to read dev mode, falling back to default: {e}");
            DevMode::default()
        }
    }
}

/// Gets the complete mode status for the frontend.
pub async fn get_mode_status(
    podman: &impl PodmanPort,
    caddy_running: &RwLock<Option<RunningCaddy>>,
    pool: &SqlitePool,
) -> Result<ModeStatus> {
    let current_mode = get_current_mode(pool).await;
    let caddy_running = caddy_running.read().await.is_some();

    Ok(ModeStatus {
        current_mode,
        podman: engine::detect(podman, Platform::current()).await,
        caddy_running,
    })
}

/// Switches to the Container mode.
///
/// 1. Verify the Engine makes the Container mode available on `platform`
/// 2. Persist the mode so background tasks see it
/// 3. Stop every native service except the Proxy local
/// 4. Regenerate the Container mode Caddyfile and apply it to the Proxy local
/// 5. Emit mode:changed
pub async fn switch_to_container(
    podman: &impl PodmanPort,
    platform: Platform,
    pool: &SqlitePool,
    emitter: &EventEmitter,
    steps: &mut impl ModeSwitchSteps,
) -> Result<()> {
    info!("[Mode] Switching to Container mode...");

    engine::detect(podman, platform).await.require_available()?;

    update_dev_mode(pool, DevMode::Container).await?;

    info!("[Mode] Stopping native services (the Proxy local stays)...");
    steps.stop_native_services().await;

    info!("[Mode] Applying the Container mode Caddyfile to the Proxy local...");
    steps.apply_local_proxy(DevMode::Container).await?;

    emitter.emit_serialized(events::MODE_CHANGED, &typed_events::ModeChanged);

    info!("[Mode] Successfully switched to Container mode");
    Ok(())
}

/// Switches to the Native mode.
///
/// 1. Persist the mode so background tasks see it
/// 2. Regenerate the native Caddyfile and apply it to the Proxy local
/// 3. Start the native services back
/// 4. Emit mode:changed
pub async fn switch_to_native(
    pool: &SqlitePool,
    emitter: &EventEmitter,
    steps: &mut impl ModeSwitchSteps,
) -> Result<()> {
    info!("[Mode] Switching to Native mode...");

    update_dev_mode(pool, DevMode::Native).await?;

    info!("[Mode] Applying the native Caddyfile to the Proxy local...");
    steps.apply_local_proxy(DevMode::Native).await?;

    info!("[Mode] Starting native services...");
    steps.start_native_services().await;

    emitter.emit_serialized(events::MODE_CHANGED, &typed_events::ModeChanged);

    info!("[Mode] Successfully switched to Native mode");
    Ok(())
}

/// Stops every native service except the Proxy local, then waits for the
/// Mailpit ports to be released so the Container mode can publish them.
pub async fn stop_native_services_except_proxy(native: &NativeStopHandles) {
    cloudflared::stop_all_tunnels_internal(native.tunnels.clone()).await;
    php::stop_all_fpm_internal(native.php_fpm.clone()).await;
    datastore::stop_all_services(native.datastore.clone()).await;
    stop_service(native.mailpit.clone(), mailpit::SERVICE).await;
    stop_service(native.reverb.clone(), reverb::SERVICE).await;
    stop_service(native.garage.clone(), garage::SERVICE).await;
    stop_service(native.typesense.clone(), typesense::SERVICE).await;

    for port in [MAILPIT_SMTP_PORT, MAILPIT_UI_PORT] {
        port_check::wait_for_port_release(port, MAILPIT_PORT_RELEASE_TIMEOUT).await;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use sqlx::sqlite::SqlitePoolOptions;

    use super::*;
    use crate::domain::services::error::ServiceError;
    use crate::infra::podman::fake::{PodmanCall, ScriptedPodman};
    use crate::shared::event_emitter::EventEmit;

    const LINUX_X64: Platform = Platform {
        os: "linux",
        arch: "x86_64",
    };

    /// One step of the switch as recorded by [`RecordingSteps`].
    #[derive(Debug, Clone, PartialEq, Eq)]
    enum Step {
        StopNatives,
        ApplyProxy(DevMode),
        StartNatives,
    }

    /// Records the steps the switch drives, and can make the Proxy local
    /// apply fail.
    #[derive(Default)]
    struct RecordingSteps {
        steps: Vec<Step>,
        proxy_failure: Option<String>,
    }

    impl ModeSwitchSteps for RecordingSteps {
        async fn stop_native_services(&mut self) {
            self.steps.push(Step::StopNatives);
        }

        async fn apply_local_proxy(&mut self, mode: DevMode) -> Result<()> {
            self.steps.push(Step::ApplyProxy(mode));
            match self.proxy_failure.take() {
                Some(detail) => Err(ServiceError::ConfigGeneration(detail)),
                None => Ok(()),
            }
        }

        async fn start_native_services(&mut self) {
            self.steps.push(Step::StartNatives);
        }
    }

    /// Event emitter that records the event names it receives.
    fn recording_emitter() -> (EventEmitter, Arc<Mutex<Vec<String>>>) {
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink = events.clone();
        let emitter: EventEmitter = Arc::new(move |event: &str, _payload: serde_json::Value| {
            sink.lock().unwrap().push(event.to_string());
        });
        // Exercise the trait object path the domain uses.
        let _: &dyn EventEmit = emitter.as_ref();
        (emitter, events)
    }

    /// A migrated SQLite database in a temp dir, with the settings singleton
    /// row the migrations insert.
    async fn test_pool() -> (tempfile::TempDir, SqlitePool) {
        let dir = tempfile::tempdir().expect("temp dir");
        let url = format!(
            "sqlite:{}?mode=rwc",
            dir.path().join("spin.sqlite").display()
        );
        let pool = SqlitePoolOptions::new()
            .max_connections(2)
            .connect(&url)
            .await
            .expect("connect temp sqlite");
        sqlx::migrate!().run(&pool).await.expect("run migrations");
        (dir, pool)
    }

    #[tokio::test]
    async fn switch_to_container_persists_stops_natives_applies_proxy_then_emits() {
        let (_dir, pool) = test_pool().await;
        let podman = ScriptedPodman::new().version(Some("6.0.2"));
        let (emitter, events) = recording_emitter();
        let mut steps = RecordingSteps::default();

        switch_to_container(&podman, Platform::MACOS_ARM64, &pool, &emitter, &mut steps)
            .await
            .expect("switch succeeds");

        assert_eq!(podman.calls(), vec![PodmanCall::ClientVersion]);
        assert_eq!(
            steps.steps,
            vec![Step::StopNatives, Step::ApplyProxy(DevMode::Container)]
        );
        assert_eq!(get_dev_mode(&pool).await.unwrap(), DevMode::Container);
        assert_eq!(
            *events.lock().unwrap(),
            vec![events::MODE_CHANGED.to_string()]
        );
    }

    #[tokio::test]
    async fn switch_to_container_refuses_without_podman_and_touches_nothing() {
        let (_dir, pool) = test_pool().await;
        let podman = ScriptedPodman::new().version(None);
        let (emitter, events) = recording_emitter();
        let mut steps = RecordingSteps::default();

        let err = switch_to_container(&podman, Platform::MACOS_ARM64, &pool, &emitter, &mut steps)
            .await
            .expect_err("switch refused");

        assert!(matches!(err, ServiceError::PodmanNotInstalled));
        assert!(steps.steps.is_empty());
        assert_eq!(get_dev_mode(&pool).await.unwrap(), DevMode::Native);
        assert!(events.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn switch_to_container_refuses_old_podman_and_unsupported_platform() {
        let (_dir, pool) = test_pool().await;
        let (emitter, _events) = recording_emitter();

        let podman = ScriptedPodman::new().version(Some("5.6.0"));
        let mut steps = RecordingSteps::default();
        let err = switch_to_container(&podman, Platform::MACOS_ARM64, &pool, &emitter, &mut steps)
            .await
            .expect_err("too old");
        assert!(matches!(err, ServiceError::PodmanTooOld { .. }));
        assert!(steps.steps.is_empty());

        let podman = ScriptedPodman::new().version(Some("6.0.2"));
        let mut steps = RecordingSteps::default();
        let err = switch_to_container(&podman, LINUX_X64, &pool, &emitter, &mut steps)
            .await
            .expect_err("unsupported platform");
        assert!(matches!(
            err,
            ServiceError::ContainerModeUnsupportedPlatform
        ));
        assert!(steps.steps.is_empty());
        assert_eq!(get_dev_mode(&pool).await.unwrap(), DevMode::Native);
    }

    #[tokio::test]
    async fn switch_to_container_surfaces_a_proxy_failure_without_emitting() {
        let (_dir, pool) = test_pool().await;
        let podman = ScriptedPodman::new().version(Some("6.0.2"));
        let (emitter, events) = recording_emitter();
        let mut steps = RecordingSteps {
            proxy_failure: Some("Caddy reload failed".into()),
            ..Default::default()
        };

        let err = switch_to_container(&podman, Platform::MACOS_ARM64, &pool, &emitter, &mut steps)
            .await
            .expect_err("proxy failure surfaces");

        assert!(matches!(err, ServiceError::ConfigGeneration(d) if d.contains("reload")));
        assert_eq!(
            steps.steps,
            vec![Step::StopNatives, Step::ApplyProxy(DevMode::Container)]
        );
        assert!(events.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn switch_to_native_persists_applies_proxy_starts_natives_then_emits() {
        let (_dir, pool) = test_pool().await;
        update_dev_mode(&pool, DevMode::Container).await.unwrap();
        let (emitter, events) = recording_emitter();
        let mut steps = RecordingSteps::default();

        switch_to_native(&pool, &emitter, &mut steps)
            .await
            .expect("switch succeeds");

        assert_eq!(
            steps.steps,
            vec![Step::ApplyProxy(DevMode::Native), Step::StartNatives]
        );
        assert_eq!(get_dev_mode(&pool).await.unwrap(), DevMode::Native);
        assert_eq!(
            *events.lock().unwrap(),
            vec![events::MODE_CHANGED.to_string()]
        );
    }

    #[tokio::test]
    async fn round_trip_leaves_the_native_mode_persisted() {
        let (_dir, pool) = test_pool().await;
        let podman = ScriptedPodman::new().version(Some("6.0.2"));
        let (emitter, events) = recording_emitter();
        let mut steps = RecordingSteps::default();

        switch_to_container(&podman, Platform::MACOS_ARM64, &pool, &emitter, &mut steps)
            .await
            .unwrap();
        switch_to_native(&pool, &emitter, &mut steps).await.unwrap();

        assert_eq!(
            steps.steps,
            vec![
                Step::StopNatives,
                Step::ApplyProxy(DevMode::Container),
                Step::ApplyProxy(DevMode::Native),
                Step::StartNatives,
            ]
        );
        assert_eq!(get_dev_mode(&pool).await.unwrap(), DevMode::Native);
        assert_eq!(events.lock().unwrap().len(), 2);
    }
}
