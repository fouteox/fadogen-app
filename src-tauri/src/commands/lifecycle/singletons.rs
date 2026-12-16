//! Automatic startup for shared singleton services.

use log::{error, info};
use sqlx::SqlitePool;

use super::handle_startup_error;
use crate::domain::services::error::Result;
use crate::domain::services::singleton::StandardServiceState;
use crate::domain::services::{garage, reverb, typesense};
use crate::error::AppError;
use crate::shared::event_emitter::EventEmitter;

/// A running service can proceed to initialization even if another task
/// started it between the state check and the start attempt.
async fn start_if_enabled(
    name: &str,
    state: &StandardServiceState,
    enabled: impl Future<Output = Result<bool>>,
    start: impl Future<Output = Result<()>>,
) -> bool {
    *state.startup_error.write().await = None;
    match enabled.await {
        Ok(true) => {}
        Ok(false) => {
            info!("[Startup] {name} installed but auto_start=false, skipping");
            return false;
        }
        Err(error) => {
            handle_startup_error(name, error, &state.startup_error).await;
            return false;
        }
    }
    if state.running.read().await.is_some() {
        info!("[Startup] {name} already running, nothing to start");
        return true;
    }
    match start.await {
        Ok(()) => true,
        Err(error) => {
            let running = error.is_already_running();
            handle_startup_error(name, error, &state.startup_error).await;
            running
        }
    }
}

pub(super) async fn start_reverb(
    emitter: EventEmitter,
    pool: &SqlitePool,
    state: &StandardServiceState,
) {
    start_if_enabled(
        "Reverb",
        state,
        reverb::repository::should_auto_start(pool),
        reverb::start_reverb_internal(emitter, pool, state.running.clone(), state.logs.clone()),
    )
    .await;
}

pub(super) async fn start_typesense(
    emitter: EventEmitter,
    pool: &SqlitePool,
    state: &StandardServiceState,
) {
    start_if_enabled(
        "Typesense",
        state,
        typesense::repository::should_auto_start(pool),
        typesense::start_typesense_internal(
            emitter,
            pool,
            state.running.clone(),
            state.logs.clone(),
        ),
    )
    .await;
}

pub(super) async fn start_garage(
    emitter: EventEmitter,
    pool: &SqlitePool,
    state: &StandardServiceState,
) {
    let ready = start_if_enabled(
        "Garage",
        state,
        garage::repository::should_auto_start(pool),
        garage::start_garage_internal(emitter, pool, state.running.clone(), state.logs.clone()),
    )
    .await;
    if !ready {
        return;
    }
    let config = match garage::repository::get_config(pool).await {
        Ok(Some(c)) => c,
        Ok(None) => return,
        Err(e) => {
            error!("[Startup] Failed to load Garage config: {}", e);
            return;
        }
    };
    if !config.is_initialized
        && let Err(e) = garage::initializer::ensure_initialized(pool).await
    {
        error!("[Startup] Garage cluster initialization failed: {}", e);
        let app_error: AppError = e.into();
        *state.startup_error.write().await = serde_json::to_value(&app_error).ok();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::services::error::ServiceError;

    #[tokio::test]
    async fn disabled_service_skips_start_and_clears_the_previous_error() {
        let state = StandardServiceState::new();
        *state.startup_error.write().await = Some(serde_json::json!("old"));
        let ready = start_if_enabled("Garage", &state, async { Ok(false) }, async {
            panic!("disabled service started")
        })
        .await;
        assert!(!ready);
        assert!(state.startup_error.read().await.is_none());
    }

    #[tokio::test]
    async fn unreadable_setting_reports_failure_without_starting() {
        let state = StandardServiceState::new();
        let ready = start_if_enabled(
            "Garage",
            &state,
            async { Err(ServiceError::InitFailed("settings unavailable".into())) },
            async { panic!("started without checking the setting") },
        )
        .await;
        assert!(!ready);
        assert!(state.startup_error.read().await.is_some());
    }

    #[tokio::test]
    async fn concurrent_start_still_allows_garage_initialization() {
        let state = StandardServiceState::new();
        let ready = start_if_enabled("Garage", &state, async { Ok(true) }, async {
            Err(ServiceError::AlreadyRunning("Garage".into()))
        })
        .await;
        assert!(ready);
        assert!(state.startup_error.read().await.is_none());
    }

    #[tokio::test]
    async fn failed_start_reports_the_error_and_skips_initialization() {
        let state = StandardServiceState::new();
        let ready = start_if_enabled("Garage", &state, async { Ok(true) }, async {
            Err(ServiceError::InitFailed("could not start".into()))
        })
        .await;
        assert!(!ready);
        assert!(state.startup_error.read().await.is_some());
    }
}
