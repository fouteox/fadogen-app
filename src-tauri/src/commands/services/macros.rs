//! Macros generating Tauri command handlers for services.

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
/// The caller must have `download`, `singleton`, `State`, and `AppState` in scope.
#[macro_export]
macro_rules! singleton_trivial_commands {
    ($service:ident, $state_field:ident, $service_id:expr) => {
        paste::paste! {
            #[tauri::command]
            #[specta::specta]
            pub async fn [<stop_ $service>](state: State<'_, AppState>) -> Result<()> {
                $crate::domain::services::core::process::stop_service(
                    state.$state_field.running.clone(),
                    $service_id,
                ).await;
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

/// Generates 5 standard Tauri commands for a versioned runtime:
/// `list_{tool}_versions`, `get_default_{tool}_version`, `download_{tool}_version`,
/// `update_{tool}_version`, `get_available_{tool}_versions`.
///
/// Commands with runtime-specific logic (set_default, remove) remain manual.
///
/// The caller must have `State`, `AppState`, `Result`, and `versioned_runtime` in scope.
#[macro_export]
macro_rules! runtime_commands {
    ($tool:ident, $state_field:ident, $VersionInfo:ty) => {
        paste::paste! {
            #[tauri::command]
            #[specta::specta]
            pub async fn [<list_ $tool _versions>](
                state: State<'_, AppState>,
                check_updates: Option<bool>,
            ) -> Result<Vec<$VersionInfo>> {
                Ok(state.$state_field.service.list_versions(check_updates.unwrap_or(false)).await?)
            }

            #[tauri::command]
            #[specta::specta]
            pub async fn [<get_default_ $tool _version>](
                state: State<'_, AppState>,
            ) -> Result<String> {
                Ok(versioned_runtime::get_default_version(&state.$state_field.service).await?)
            }

            #[tauri::command]
            #[specta::specta]
            pub async fn [<download_ $tool _version>](
                version: String,
                state: State<'_, AppState>,
            ) -> Result<()> {
                Ok(state.$state_field.service.download_version(&state.emitter, &version).await?)
            }

            #[tauri::command]
            #[specta::specta]
            pub async fn [<update_ $tool _version>](
                version: String,
                state: State<'_, AppState>,
            ) -> Result<()> {
                Ok(state.$state_field.service.update_version(&state.emitter, &version).await?)
            }

            #[tauri::command]
            #[specta::specta]
            pub async fn [<get_available_ $tool _versions>](
                state: State<'_, AppState>,
            ) -> Result<Vec<String>> {
                Ok(versioned_runtime::get_available_versions(&state.$state_field.service).await?)
            }
        }
    };
}

/// Generates 2 standard Tauri commands for a companion tool:
/// `get_{tool}_info`, `install_{tool}`.
///
/// The caller must have `State`, `AppState`, `Result`, and `CompanionToolInfo` in scope.
/// `$companion_expr` builds the companion from `state` (e.g., `state.node.service.bun_companion()`).
#[macro_export]
macro_rules! companion_commands {
    ($tool:ident, $state_field:ident, $info_method:ident, $install_method:ident) => {
        paste::paste! {
            #[tauri::command]
            #[specta::specta]
            pub async fn [<get_ $tool _info>](
                state: State<'_, AppState>,
                check_updates: Option<bool>,
            ) -> Result<CompanionToolInfo> {
                Ok(state.$state_field.service.$info_method(check_updates.unwrap_or(false)).await?)
            }

            #[tauri::command]
            #[specta::specta]
            pub async fn [<install_ $tool>](
                state: State<'_, AppState>,
            ) -> Result<()> {
                Ok(state.$state_field.service.$install_method(&state.emitter).await?)
            }
        }
    };
}
