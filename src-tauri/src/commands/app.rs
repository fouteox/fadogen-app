use crate::AppState;
use crate::domain::{projects, teams};
use crate::shared::constants::events;
use crate::shared::events as typed_events;
use std::sync::atomic::Ordering;

#[tauri::command]
#[specta::specta]
pub fn consume_initial_minimize(state: tauri::State<'_, AppState>) -> bool {
    state.initial_minimize_pending.load(Ordering::Relaxed)
}

#[tauri::command]
#[specta::specta]
pub async fn post_onboarding_init(state: tauri::State<'_, AppState>) -> crate::error::Result<()> {
    let emitter = state.emitter.clone();
    let pool = state.db.clone();
    let watchers = state.projects.directory_watchers.clone();
    let sync_slot = state.sync.clone();

    let sync_emitter = emitter.clone();
    tokio::join!(
        async {
            super::lifecycle::auto_start_services(&state).await;
            emitter.emit_serialized(events::SERVICES_READY, &typed_events::ServicesReady);
        },
        projects::restore_watchers_on_startup(
            &emitter,
            &state.projects.service,
            &state.db,
            state.php.running_fpm.clone(),
            state.caddy.running.clone(),
            crate::commands::services::mode::deleted_project_cleanup(&state),
            watchers,
        ),
        teams::sync::initialize_sync(sync_emitter, pool, sync_slot),
    );

    Ok(())
}
