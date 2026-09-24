//! Tauri commands for datastore services.

use log::info;
use serde::Serialize;
use tauri::State;

use crate::AppState;
use crate::domain::services::core::ServiceCredentials;
use crate::domain::services::datastore::model::{
    AvailableServiceVersion, ServiceType, ServiceVersionInfo, ServicesMetadata,
};
use crate::domain::services::datastore::ports;
use crate::domain::services::datastore::ports::PortValidation;
use crate::domain::services::error::ServiceError;
use crate::error::Result;

/// Map of service-id → serialized startup error, returned by
/// [`get_datastore_startup_errors`].
///
/// Stored at runtime as `HashMap<String, serde_json::Value>` (we can't store
/// `AppError` directly because it isn't `Clone`), but exposed to TypeScript
/// as `Record<string, AppError>` to match what the runtime actually
/// serializes into each slot. The transparent wrapper means the JSON shape
/// is identical to the inner map.
#[derive(Serialize, specta::Type)]
#[serde(transparent)]
pub struct StartupErrorMap(
    #[specta(type = std::collections::HashMap<String, crate::error::AppError>)]
    std::collections::HashMap<String, serde_json::Value>,
);

/// Lists all installed services with their status.
#[tauri::command]
#[specta::specta]
pub async fn list_services(
    state: State<'_, AppState>,
    check_updates: Option<bool>,
) -> Result<Vec<ServiceVersionInfo>> {
    let metadata = if check_updates.unwrap_or(false) {
        state.datastore.service.refresh_metadata().await.ok()
    } else {
        state
            .datastore
            .service
            .metadata_cache()
            .read()
            .await
            .clone()
    };

    Ok(state
        .datastore
        .service
        .list_services(metadata.as_ref())
        .await?)
}

/// Lists databases only.
#[tauri::command]
#[specta::specta]
pub async fn list_databases(
    state: State<'_, AppState>,
    check_updates: Option<bool>,
) -> Result<Vec<ServiceVersionInfo>> {
    let all = list_services(state, check_updates).await?;
    Ok(all
        .into_iter()
        .filter(|s| s.service_type.is_database())
        .collect())
}

/// Lists caches only.
#[tauri::command]
#[specta::specta]
pub async fn list_caches(
    state: State<'_, AppState>,
    check_updates: Option<bool>,
) -> Result<Vec<ServiceVersionInfo>> {
    let all = list_services(state, check_updates).await?;
    Ok(all
        .into_iter()
        .filter(|s| s.service_type.is_cache())
        .collect())
}

/// Gets available service versions from the server.
#[tauri::command]
#[specta::specta]
pub async fn get_available_services(
    state: State<'_, AppState>,
) -> Result<Vec<AvailableServiceVersion>> {
    let metadata = state.datastore.service.refresh_metadata().await?;
    Ok(state
        .datastore
        .service
        .get_available_services(&metadata)
        .await?)
}

/// Refreshes services metadata from the server.
#[tauri::command]
#[specta::specta]
pub async fn refresh_services_metadata(state: State<'_, AppState>) -> Result<ServicesMetadata> {
    info!("[Services] Refreshing metadata...");
    let metadata = state.datastore.service.refresh_metadata().await?;
    info!(
        "[Services] Metadata refreshed: {} service types",
        metadata.len()
    );
    Ok(metadata)
}

/// Downloads and installs a service version.
#[tauri::command]
#[specta::specta]
pub async fn install_service(
    service_type: ServiceType,
    major: String,
    port: u16,
    auto_start: bool,
    state: State<'_, AppState>,
) -> Result<ServiceVersionInfo> {
    Ok(state
        .datastore
        .service
        .install_service(&state.emitter, service_type, &major, port, auto_start)
        .await?)
}

/// Runs `work` as a change that can stop a running service, or refuses
/// before running it while a project is being generated: a native
/// generation relies on the native instance it resolved, from before its
/// pipeline to its last migration. Until `work` ends, on every exit path,
/// no generation may start. The one arbitration of the update, the
/// reconfiguration, the stop and the removal.
async fn change_service<T>(
    state: &AppState,
    gesture: &str,
    work: impl AsyncFnOnce() -> Result<T>,
) -> Result<T> {
    let _change = state
        .generation_gate
        .try_begin_service_change()
        .map_err(|_| {
            ServiceError::InvalidInput(format!(
                "Cannot {gesture} a service while a project is being generated"
            ))
        })?;
    work().await
}

/// Updates a service to the latest published version and archive.
#[tauri::command]
#[specta::specta]
pub async fn update_service(id: String, state: State<'_, AppState>) -> Result<ServiceVersionInfo> {
    update_service_inner(&id, &state).await
}

async fn update_service_inner(id: &str, state: &AppState) -> Result<ServiceVersionInfo> {
    change_service(state, "update", async || {
        Ok(state
            .datastore
            .service
            .update_service(&state.emitter, id)
            .await?)
    })
    .await
}

/// Removes a service version.
#[tauri::command]
#[specta::specta]
pub async fn remove_service(
    id: String,
    delete_data: bool,
    state: State<'_, AppState>,
) -> Result<()> {
    remove_service_inner(&id, delete_data, &state).await
}

async fn remove_service_inner(id: &str, delete_data: bool, state: &AppState) -> Result<()> {
    change_service(state, "remove", async || {
        Ok(state
            .datastore
            .service
            .remove_service(id, delete_data)
            .await?)
    })
    .await
}

/// Starts a service.
#[tauri::command]
#[specta::specta]
pub async fn start_service(id: String, state: State<'_, AppState>) -> Result<()> {
    Ok(state
        .datastore
        .service
        .start_service(&state.emitter, &id)
        .await?)
}

/// Stops a service.
#[tauri::command]
#[specta::specta]
pub async fn stop_service(id: String, state: State<'_, AppState>) -> Result<()> {
    stop_service_inner(&id, &state).await
}

async fn stop_service_inner(id: &str, state: &AppState) -> Result<()> {
    change_service(state, "stop", async || {
        Ok(state.datastore.service.stop_service(id).await?)
    })
    .await
}

/// Updates service configuration (port, auto_start).
#[tauri::command]
#[specta::specta]
pub async fn update_service_config(
    id: String,
    port: u16,
    auto_start: bool,
    state: State<'_, AppState>,
) -> Result<()> {
    update_service_config_inner(&id, port, auto_start, &state).await
}

async fn update_service_config_inner(
    id: &str,
    port: u16,
    auto_start: bool,
    state: &AppState,
) -> Result<()> {
    change_service(state, "reconfigure", async || {
        Ok(state
            .datastore
            .service
            .update_config(&state.emitter, id, port, auto_start)
            .await?)
    })
    .await
}

/// Validates a port for a service.
#[tauri::command]
#[specta::specta]
pub async fn validate_service_port(
    port: u16,
    exclude_service_id: Option<String>,
    state: State<'_, AppState>,
) -> Result<PortValidation> {
    Ok(ports::validate_port(&state.db, port, exclude_service_id.as_deref()).await?)
}

/// Suggests the next available port for a service type.
#[tauri::command]
#[specta::specta]
pub async fn suggest_service_port(
    service_type: ServiceType,
    state: State<'_, AppState>,
) -> Result<u16> {
    Ok(ports::suggest_port(&state.db, service_type).await?)
}

/// Gets logs for a service.
#[tauri::command]
#[specta::specta]
pub fn get_service_logs(id: String, state: State<'_, AppState>) -> Vec<String> {
    state.datastore.service.get_logs(&id)
}

/// Clears logs for a service.
#[tauri::command]
#[specta::specta]
pub fn clear_service_logs(id: String, state: State<'_, AppState>) {
    state.datastore.service.clear_logs(&id);
}

/// Gets startup errors for datastore services.
#[tauri::command]
#[specta::specta]
pub async fn get_datastore_startup_errors(state: State<'_, AppState>) -> Result<StartupErrorMap> {
    Ok(StartupErrorMap(
        state.datastore.startup_errors.read().await.clone(),
    ))
}

/// Clears startup error for a specific service.
#[tauri::command]
#[specta::specta]
pub async fn clear_datastore_startup_error(id: String, state: State<'_, AppState>) -> Result<()> {
    state.datastore.startup_errors.write().await.remove(&id);
    Ok(())
}

/// Returns default credentials for a service.
#[tauri::command]
#[specta::specta]
pub async fn get_service_credentials(
    id: String,
    state: State<'_, AppState>,
) -> Result<ServiceCredentials> {
    Ok(state.datastore.service.get_credentials(&id).await?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::projects::error::ProjectError;
    #[cfg(unix)]
    use crate::domain::services::datastore::model::RunningService;
    use crate::domain::services::datastore::model::ServiceVersion;
    use crate::domain::services::datastore::repository;
    use crate::error::AppError;
    use crate::shared::event_emitter::EventEmitter;
    use std::sync::Arc;

    /// Names of the events an app state emitted, in order.
    type Emitted = Arc<parking_lot::Mutex<Vec<String>>>;

    /// An app state over a temporary SQLite, recording the events it emits.
    async fn test_state() -> (tempfile::TempDir, AppState, Emitted) {
        let dir = tempfile::tempdir().expect("temp dir");
        let db_path = dir.path().join("fadogen-test.sqlite");
        let url = format!("sqlite:{}?mode=rwc", db_path.display());
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(5)
            .connect(&url)
            .await
            .expect("connect temp sqlite");
        sqlx::migrate!().run(&pool).await.expect("run migrations");
        let emitted = Emitted::default();
        let record = emitted.clone();
        let emitter: EventEmitter = Arc::new(move |event: &str, _: serde_json::Value| {
            record.lock().push(event.to_string());
        });
        (dir, AppState::new(pool, emitter), emitted)
    }

    /// Registers a stopped Redis under a major no install shares, so that
    /// no gesture ever finds real binaries for it.
    async fn installed(state: &AppState) -> ServiceVersion {
        let major = format!("test-{}", uuid::Uuid::new_v4());
        let service = ServiceVersion::new(ServiceType::Redis, major, "8.0.3", "a".repeat(64), 0);
        repository::register_service(&state.db, &service)
            .await
            .expect("register the service");
        service
    }

    /// Tracks a live process as the running instance of `service`, the way
    /// a started database is tracked, and returns its pid.
    #[cfg(unix)]
    async fn track_test_process(state: &AppState, service: &ServiceVersion) -> u32 {
        let child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .expect("spawn a stand-in process");
        let pid = child.id();
        state.datastore.running_services.write().await.insert(
            service.id.clone(),
            RunningService {
                child,
                pid,
                service_type: service.service_type,
                major: service.major.clone(),
                port: service.port,
            },
        );
        pid
    }

    /// Untracks and kills the stand-in process, and tells whether the same
    /// process was still tracked and alive.
    #[cfg(unix)]
    async fn reap_test_process(state: &AppState, id: &str, pid: u32) -> bool {
        let Some(mut running) = state.datastore.running_services.write().await.remove(id) else {
            return false;
        };
        let alive = running.pid == pid && running.child.try_wait().expect("status").is_none();
        let _ = running.child.kill();
        running.child.wait().expect("reap the stand-in process");
        alive
    }

    /// Runs `gesture` while `service` runs and checks that it met `refusal`
    /// with nothing done: the same process still runs, the app lists the
    /// service as before, and nothing was announced or fetched.
    #[cfg(unix)]
    async fn assert_refused_before_any_effect(
        state: &AppState,
        emitted: &Emitted,
        service: &ServiceVersion,
        refusal: &str,
        gesture: impl Future<Output = Result<()>>,
    ) {
        let pid = track_test_process(state, service).await;
        let listed = state.datastore.service.list_services(None).await;
        let result = gesture.await;
        let relisted = state.datastore.service.list_services(None).await;
        let still_running = reap_test_process(state, &service.id, pid).await;
        let announced = emitted.lock().clone();
        let fetched = state
            .datastore
            .service
            .metadata_cache()
            .read()
            .await
            .is_some();

        assert!(still_running, "the same database process must keep running");
        assert_eq!(
            serde_json::to_value(relisted.expect("relist")).unwrap(),
            serde_json::to_value(listed.expect("list")).unwrap(),
            "nothing may be written"
        );
        assert!(
            announced.is_empty(),
            "nothing may be announced: {announced:?}"
        );
        assert!(!fetched, "no metadata may be fetched");
        assert!(
            matches!(
                &result,
                Err(AppError::Service(ServiceError::InvalidInput(message))) if message == refusal
            ),
            "expected the refusal {refusal:?}, got {result:?}"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_generation_refuses_an_update_before_it_acts() {
        // An update stops a running database before installing: under a
        // native generation, the database creation or the migrations would
        // then fail, and the failure deletes the project.
        let (_dir, state, emitted) = test_state().await;
        let service = installed(&state).await;
        let _generation = state
            .generation_gate
            .try_begin_generation()
            .expect("start a generation");

        assert_refused_before_any_effect(
            &state,
            &emitted,
            &service,
            "Cannot update a service while a project is being generated",
            async { update_service_inner(&service.id, &state).await.map(|_| ()) },
        )
        .await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_generation_refuses_a_reconfiguration_before_it_acts() {
        // A reconfiguration restarts a running database, even when only
        // its auto-start changes.
        let (_dir, state, emitted) = test_state().await;
        let service = installed(&state).await;
        let _generation = state
            .generation_gate
            .try_begin_generation()
            .expect("start a generation");

        assert_refused_before_any_effect(
            &state,
            &emitted,
            &service,
            "Cannot reconfigure a service while a project is being generated",
            update_service_config_inner(&service.id, 6390, false, &state),
        )
        .await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_generation_refuses_a_stop_before_it_acts() {
        let (_dir, state, emitted) = test_state().await;
        let service = installed(&state).await;
        let _generation = state
            .generation_gate
            .try_begin_generation()
            .expect("start a generation");

        assert_refused_before_any_effect(
            &state,
            &emitted,
            &service,
            "Cannot stop a service while a project is being generated",
            stop_service_inner(&service.id, &state),
        )
        .await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_generation_refuses_a_removal_before_it_acts() {
        let (_dir, state, emitted) = test_state().await;
        let service = installed(&state).await;
        let _generation = state
            .generation_gate
            .try_begin_generation()
            .expect("start a generation");

        assert_refused_before_any_effect(
            &state,
            &emitted,
            &service,
            "Cannot remove a service while a project is being generated",
            remove_service_inner(&service.id, true, &state),
        )
        .await;
    }

    #[tokio::test]
    async fn without_a_generation_an_update_and_a_reconfiguration_proceed() {
        let (_dir, state, _) = test_state().await;
        let service = installed(&state).await;

        // The update reaches its own checks, the missing row before any
        // metadata is fetched.
        let update = update_service_inner("absent", &state).await;
        assert!(
            matches!(update, Err(AppError::Service(ServiceError::NotFound(_)))),
            "the update must reach the missing row, not a refusal: {update:?}"
        );

        update_service_config_inner(&service.id, 6390, false, &state)
            .await
            .expect("reconfigure a stopped service");
        let listed = state.datastore.service.list_services(None).await;
        let listed = listed.expect("list");
        assert_eq!((listed[0].port, listed[0].auto_start), (6390, false));
    }

    /// Tries a generation whose work only records that it ran, and tells
    /// what the generation returned and whether its work ran.
    async fn try_generation(state: &AppState) -> (Result<()>, bool) {
        let ran = std::cell::Cell::new(false);
        let result = crate::commands::projects::generate(state, async || {
            ran.set(true);
            Ok(())
        })
        .await;
        (result, ran.get())
    }

    #[tokio::test]
    async fn an_update_in_progress_refuses_a_generation_before_any_effect() {
        // An update keeps the database stopped while it downloads and
        // installs: a generation starting then would bring it back up by its
        // pre-pipeline plan, and the update would fail on AlreadyRunning.
        let (_dir, state, emitted) = test_state().await;
        let (entered, update_entered) = tokio::sync::oneshot::channel();
        let (finish, update_finishes) = tokio::sync::oneshot::channel::<()>();

        let update = change_service(&state, "update", async || {
            entered.send(()).expect("announce the update");
            update_finishes.await.expect("the update is released");
            Err::<(), _>(ServiceError::NotFound("failed update".into()).into())
        });
        let during_update = async {
            update_entered.await.expect("the update started");
            let attempt = try_generation(&state).await;
            let announced = emitted.lock().clone();
            finish.send(()).expect("release the update");
            (attempt, announced)
        };
        let (updated, ((refused, ran), announced)) = tokio::join!(update, during_update);

        assert!(
            matches!(
                refused,
                Err(AppError::Project(ProjectError::ServiceChangeInProgress))
            ),
            "expected the refusal, got {refused:?}"
        );
        assert!(!ran, "no plan may be played, no step launched");
        assert!(
            announced.is_empty(),
            "nothing may be announced: {announced:?}"
        );
        assert!(updated.is_err(), "the update ends in failure");

        let (after, ran) = try_generation(&state).await;
        after.expect("an update ended in failure frees the generation");
        assert!(ran);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_generation_in_progress_refuses_an_update_before_it_acts() {
        let (_dir, state, emitted) = test_state().await;
        let service = installed(&state).await;
        let (entered, generation_entered) = tokio::sync::oneshot::channel();
        let (finish, generation_finishes) = tokio::sync::oneshot::channel::<()>();

        let generation = crate::commands::projects::generate(&state, async || {
            entered.send(()).expect("announce the generation");
            generation_finishes
                .await
                .expect("the generation is released");
            Ok(())
        });
        let during_generation = async {
            generation_entered.await.expect("the generation started");
            emitted.lock().clear();
            assert_refused_before_any_effect(
                &state,
                &emitted,
                &service,
                "Cannot update a service while a project is being generated",
                async { update_service_inner(&service.id, &state).await.map(|_| ()) },
            )
            .await;
            finish.send(()).expect("release the generation");
        };
        let (generated, ()) = tokio::join!(generation, during_generation);
        generated.expect("the generation ends");
    }

    #[tokio::test]
    async fn an_update_failed_on_its_own_checks_frees_the_generation() {
        let (_dir, state, _) = test_state().await;

        let update = update_service_inner("absent", &state).await;
        assert!(
            matches!(update, Err(AppError::Service(ServiceError::NotFound(_)))),
            "the update fails on the missing row: {update:?}"
        );
        let reconfiguration = update_service_config_inner("absent", 0, false, &state).await;
        assert!(reconfiguration.is_err(), "the reconfiguration fails");

        let (generation, ran) = try_generation(&state).await;
        generation.expect("a failed update frees the generation");
        assert!(ran);
    }
}
