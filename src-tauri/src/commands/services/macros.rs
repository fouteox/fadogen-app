//! Macros generating Tauri command handlers for singleton services.

/// Creates a progress callback reference for Tauri IPC channel download commands.
#[macro_export]
macro_rules! progress_fn {
    ($ch:expr) => {
        &|p| {
            let _ = $ch.send(p.clone());
        }
    };
}

/// Generates the 7 standard Tauri commands for a singleton service:
/// `get_{service}_status`, `install_{service}`, `remove_{service}`, `start_{service}`,
/// `update_{service}_config`, `check_{service}_update`, `update_{service}`.
///
/// The caller must have `singleton`, `State`, `AppState`, and `Result` in scope.
#[macro_export]
macro_rules! singleton_commands {
    ($service:ident, $state_field:ident, $Ops:ident, $StatusResponse:ty) => {
        paste::paste! {
            #[tauri::command]
            #[specta::specta]
            pub async fn [<get_ $service _status>](
                state: State<'_, AppState>,
            ) -> Result<$StatusResponse> {
                Ok(singleton::get_status(&$Ops, &state.db, &state.$state_field).await?)
            }

            #[tauri::command]
            #[specta::specta]
            pub async fn [<install_ $service>](
                state: State<'_, AppState>,
                port: Option<u16>,
                auto_start: Option<bool>,
            ) -> Result<$StatusResponse> {
                Ok(singleton::install(
                    &$Ops,
                    &state.emitter,
                    &state.db,
                    &state.$state_field,
                    &state.caddy.running,
                    port,
                    auto_start,
                )
                .await?)
            }

            #[tauri::command]
            #[specta::specta]
            pub async fn [<remove_ $service>](state: State<'_, AppState>) -> Result<()> {
                Ok(singleton::remove(&$Ops, &state.$state_field, &state.caddy.running, &state.db).await?)
            }

            #[tauri::command]
            #[specta::specta]
            pub async fn [<start_ $service>](
                state: State<'_, AppState>,
            ) -> Result<()> {
                Ok(singleton::start(&$Ops, state.emitter.clone(), &state.db, &state.$state_field).await?)
            }

            #[tauri::command]
            #[specta::specta]
            pub async fn [<update_ $service _config>](
                state: State<'_, AppState>,
                port: u16,
                auto_start: bool,
            ) -> Result<()> {
                Ok(singleton::update_config(
                    &$Ops,
                    &state.db,
                    &state.$state_field,
                    &state.caddy.running,
                    port,
                    auto_start,
                    state.emitter.clone(),
                )
                .await?)
            }

            #[tauri::command]
            #[specta::specta]
            pub async fn [<check_ $service _update>](
                state: State<'_, AppState>,
            ) -> Result<Option<String>> {
                Ok(singleton::check_update(&$Ops, &state.db, &state.$state_field).await?)
            }

            #[tauri::command]
            #[specta::specta]
            pub async fn [<update_ $service>](
                state: State<'_, AppState>,
            ) -> Result<$StatusResponse> {
                Ok(singleton::update_service(&$Ops, &state.emitter, &state.db, &state.$state_field).await?)
            }
        }
    };
}

/// Generates trivial Tauri commands for singleton services:
/// `stop_$service`, `get_${service}_logs`, `clear_${service}_logs`, `refresh_${service}_metadata`.
///
/// The caller must have `manager`, `download`, `singleton`, `State`, and `AppState` in scope.
#[macro_export]
macro_rules! singleton_trivial_commands {
    ($service:ident, $state_field:ident) => {
        paste::paste! {
            #[tauri::command]
            #[specta::specta]
            pub async fn [<stop_ $service>](state: State<'_, AppState>) -> Result<()> {
                manager::[<stop_ $service _internal>](state.$state_field.running.clone()).await;
                Ok(())
            }

            #[tauri::command]
            #[specta::specta]
            pub fn [<get_ $service _logs>](state: State<'_, AppState>) -> Vec<String> {
                singleton::get_logs(&state.$state_field.logs)
            }

            #[tauri::command]
            #[specta::specta]
            pub fn [<clear_ $service _logs>](state: State<'_, AppState>) {
                singleton::clear_logs(&state.$state_field.logs);
            }

            #[tauri::command]
            #[specta::specta]
            pub async fn [<refresh_ $service _metadata>](state: State<'_, AppState>) -> Result<()> {
                Ok(singleton::refresh_singleton_metadata(&state.$state_field.metadata, download::fetch_metadata()).await?)
            }
        }
    };
}
