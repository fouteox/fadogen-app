//! Macros for singleton service command generation and trait implementation.

/// Generates the 7 standard Tauri commands for a singleton service:
/// `get_{service}_status`, `install_{service}`, `remove_{service}`, `start_{service}`,
/// `update_{service}_config`, `check_{service}_update`, `update_{service}`.
///
/// The caller must have `common`, `State`, `AppState`, and `Result` in scope.
#[macro_export]
macro_rules! singleton_commands {
    ($service:ident, $state_field:ident, $Ops:ident, $StatusResponse:ty) => {
        paste::paste! {
            #[tauri::command]
            pub async fn [<get_ $service _status>](
                state: State<'_, AppState>,
            ) -> Result<$StatusResponse> {
                common::get_status(&$Ops, &state.db, &state.$state_field).await
            }

            #[tauri::command]
            pub async fn [<install_ $service>](
                state: State<'_, AppState>,
                app: tauri::AppHandle,
                port: Option<u16>,
                auto_start: Option<bool>,
            ) -> Result<$StatusResponse> {
                common::install(
                    &$Ops,
                    &app,
                    &state.db,
                    &state.$state_field,
                    &state.caddy.running,
                    port,
                    auto_start,
                )
                .await
            }

            #[tauri::command]
            pub async fn [<remove_ $service>](state: State<'_, AppState>) -> Result<()> {
                common::remove(&$Ops, &state.$state_field, &state.caddy.running, &state.db).await
            }

            #[tauri::command]
            pub async fn [<start_ $service>](
                state: State<'_, AppState>,
                app: tauri::AppHandle,
            ) -> Result<()> {
                common::start(&$Ops, app, &state.db, &state.$state_field).await
            }

            #[tauri::command]
            pub async fn [<update_ $service _config>](
                state: State<'_, AppState>,
                app: tauri::AppHandle,
                port: u16,
                auto_start: bool,
            ) -> Result<()> {
                common::update_config(
                    &$Ops,
                    &state.db,
                    &state.$state_field,
                    &state.caddy.running,
                    port,
                    auto_start,
                    app,
                )
                .await
            }

            #[tauri::command]
            pub async fn [<check_ $service _update>](
                state: State<'_, AppState>,
            ) -> Result<Option<String>> {
                common::check_update(&$Ops, &state.db, &state.$state_field).await
            }

            #[tauri::command]
            pub async fn [<update_ $service>](
                state: State<'_, AppState>,
                app: tauri::AppHandle,
            ) -> Result<$StatusResponse> {
                common::update_service(&$Ops, &app, &state.db, &state.$state_field).await
            }
        }
    };
}

/// Generates trivial Tauri commands for singleton services:
/// `stop_$service`, `get_${service}_logs`, `clear_${service}_logs`, `refresh_${service}_metadata`.
///
/// The caller must have `super::manager`, `super::download`, `common`, `State`, and `AppState` in scope.
#[macro_export]
macro_rules! singleton_trivial_commands {
    ($service:ident, $state_field:ident) => {
        paste::paste! {
            #[tauri::command]
            pub async fn [<stop_ $service>](state: State<'_, AppState>) -> Result<()> {
                manager::[<stop_ $service _internal>](state.$state_field.running.clone()).await;
                Ok(())
            }

            #[tauri::command]
            pub fn [<get_ $service _logs>](state: State<'_, AppState>) -> Vec<String> {
                common::get_logs(&state.$state_field.logs)
            }

            #[tauri::command]
            pub fn [<clear_ $service _logs>](state: State<'_, AppState>) {
                common::clear_logs(&state.$state_field.logs);
            }

            #[tauri::command]
            pub async fn [<refresh_ $service _metadata>](state: State<'_, AppState>) -> Result<()> {
                common::refresh_singleton_metadata(&state.$state_field.metadata, download::fetch_metadata()).await
            }
        }
    };
}

/// Implements all singleton sub-traits (`SingletonIdentity`, `SingletonRepository`,
/// `SingletonDownloader`, `SingletonProcess`, `SingletonHooks`) for a service.
///
/// Two forms:
/// - **Simple** (Reverb, Typesense): generates all impls with default hooks.
/// - **With hooks** (Garage): same impls, plus custom overrides for
///   `handle_auto_start`, `post_start`, and/or `on_port_changed`.
///
/// The caller must have `super::{repository, download, manager}` and the config type in scope.
#[macro_export]
macro_rules! singleton_ops_impl {
    // Internal: SingletonIdentity
    (@identity $Ops:ident, $Config:ty, $service_id:expr, $default_port:expr,
     build_config: |$v:ident, $p:ident, $a:ident| $build:expr
    ) => {
        impl $crate::domain::services::common::SingletonIdentity for $Ops {
            type Config = $Config;

            fn service_id(&self) -> $crate::domain::services::ServiceId {
                $service_id
            }

            fn default_port(&self) -> u16 {
                $default_port
            }

            fn build_config(
                &self,
                $v: String,
                $p: u16,
                $a: bool,
            ) -> $crate::error::Result<$Config> {
                $build
            }
        }
    };

    // Internal: SingletonRepository
    (@repository $Ops:ident, $Config:ty) => {
        impl $crate::domain::services::common::SingletonRepository for $Ops {
            async fn is_installed(&self, pool: &sqlx::SqlitePool) -> $crate::error::Result<bool> {
                repository::is_installed(pool).await
            }

            async fn get_config(
                &self,
                pool: &sqlx::SqlitePool,
            ) -> $crate::error::Result<Option<$Config>> {
                repository::get_config(pool).await
            }

            async fn register(
                &self,
                pool: &sqlx::SqlitePool,
                config: &$Config,
            ) -> $crate::error::Result<()> {
                repository::register(pool, config).await
            }

            async fn unregister(&self, pool: &sqlx::SqlitePool) -> $crate::error::Result<()> {
                repository::unregister(pool).await
            }

            async fn update_config_db(
                &self,
                pool: &sqlx::SqlitePool,
                port: u16,
                auto_start: bool,
            ) -> $crate::error::Result<()> {
                repository::update_config(pool, port, auto_start).await
            }

            async fn update_version_db(
                &self,
                pool: &sqlx::SqlitePool,
                version: &str,
            ) -> $crate::error::Result<()> {
                repository::update_version(pool, version).await
            }
        }
    };

    // Internal: SingletonDownloader
    (@downloader $Ops:ident) => {
        impl $crate::domain::services::common::SingletonDownloader for $Ops {
            async fn fetch_metadata(
                &self,
            ) -> $crate::error::Result<$crate::domain::services::common::ServiceMetadata> {
                download::fetch_metadata().await
            }

            async fn download_and_extract(
                &self,
                app: &tauri::AppHandle,
                meta: &$crate::domain::services::common::ServiceMetadata,
            ) -> $crate::error::Result<()> {
                download::download_and_extract(app, meta).await
            }

            async fn remove_installation(&self) -> $crate::error::Result<()> {
                download::remove_installation().await
            }
        }
    };

    // Internal: SingletonProcess
    (@process $Ops:ident, $start:path, $stop:path) => {
        impl $crate::domain::services::common::SingletonProcess for $Ops {
            async fn start_process(
                &self,
                app: tauri::AppHandle,
                pool: &sqlx::SqlitePool,
                running: std::sync::Arc<
                    tokio::sync::RwLock<Option<$crate::domain::services::common::RunningSingleton>>,
                >,
                logs: std::sync::Arc<parking_lot::RwLock<std::collections::VecDeque<String>>>,
            ) -> $crate::error::Result<()> {
                $start(app, pool, running, logs).await
            }

            async fn stop_process(
                &self,
                running: std::sync::Arc<
                    tokio::sync::RwLock<Option<$crate::domain::services::common::RunningSingleton>>,
                >,
            ) {
                $stop(running).await;
            }
        }
    };

    // Simple form (no hooks) — Reverb, Typesense
    (
        $Ops:ident, $Config:ty, $service_id:expr, $default_port:expr,
        build_config: |$v:ident, $p:ident, $a:ident| $build:expr,
        start_fn: $start:path,
        stop_fn: $stop:path
    ) => {
        $crate::singleton_ops_impl!(@identity $Ops, $Config, $service_id, $default_port,
            build_config: |$v, $p, $a| $build);
        $crate::singleton_ops_impl!(@repository $Ops, $Config);
        $crate::singleton_ops_impl!(@downloader $Ops);
        $crate::singleton_ops_impl!(@process $Ops, $start, $stop);
        impl $crate::domain::services::common::SingletonHooks for $Ops {}
    };

    // Hooks form — Garage (custom handle_auto_start, post_start, on_port_changed)
    (
        $Ops:ident, $Config:ty, $service_id:expr, $default_port:expr,
        build_config: |$v:ident, $p:ident, $a:ident| $build:expr,
        start_fn: $start:path,
        stop_fn: $stop:path,
        hooks: { $($hook:item)* }
    ) => {
        $crate::singleton_ops_impl!(@identity $Ops, $Config, $service_id, $default_port,
            build_config: |$v, $p, $a| $build);
        $crate::singleton_ops_impl!(@repository $Ops, $Config);
        $crate::singleton_ops_impl!(@downloader $Ops);
        $crate::singleton_ops_impl!(@process $Ops, $start, $stop);
        impl $crate::domain::services::common::SingletonHooks for $Ops {
            $($hook)*
        }
    };
}

/// Generates `fetch_metadata`, `download_and_extract`, and `remove_installation` for singleton
/// service download modules.
///
/// Two forms:
/// - **`platform_specific`** (Garage, Typesense): metadata URL includes platform and arch.
/// - **`custom`** (Reverb): caller provides its own `fetch_metadata`; macro only generates
///   `download_and_extract` and `remove_installation`.
#[macro_export]
macro_rules! singleton_download {
    // Platform-specific metadata URL (Garage, Typesense)
    (platform_specific {
        service: $service_id:expr,
        install_dir: $install_dir:expr,
        verify_path: $verify_path:expr,
        verify_desc: $verify_desc:expr,
        executable: $executable:expr,
        remove_dirs: [$($dir:expr),+ $(,)?] $(,)?
    }) => {
        pub async fn fetch_metadata() -> $crate::error::Result<$crate::domain::services::common::ServiceMetadata> {
            let platform = $crate::infrastructure::paths::platform_name();
            let arch = $crate::infrastructure::paths::arch_name();
            let url = format!(
                "{}/metadata-{}-{}-{}.json",
                $crate::infrastructure::BINARIES_BASE_URL,
                $service_id.as_str(),
                platform,
                arch
            );
            log::debug!("[{}] Fetching metadata from {}", $service_id.display_name(), url);
            $crate::infrastructure::fetch_json(&url, 300).await
        }

        $crate::singleton_download!(@shared
            service: $service_id,
            install_dir: $install_dir,
            verify_path: $verify_path,
            verify_desc: $verify_desc,
            executable: $executable,
            remove_dirs: [$($dir),+]
        );
    };

    // Custom fetch_metadata provided by caller; macro generates download + remove only
    (custom {
        service: $service_id:expr,
        install_dir: $install_dir:expr,
        verify_path: $verify_path:expr,
        verify_desc: $verify_desc:expr,
        executable: $executable:expr,
        remove_dirs: [$($dir:expr),+ $(,)?] $(,)?
    }) => {
        $crate::singleton_download!(@shared
            service: $service_id,
            install_dir: $install_dir,
            verify_path: $verify_path,
            verify_desc: $verify_desc,
            executable: $executable,
            remove_dirs: [$($dir),+]
        );
    };

    // Internal: shared download_and_extract + remove_installation
    (@shared
        service: $service_id:expr,
        install_dir: $install_dir:expr,
        verify_path: $verify_path:expr,
        verify_desc: $verify_desc:expr,
        executable: $executable:expr,
        remove_dirs: [$($dir:expr),+]
    ) => {
        pub async fn download_and_extract(
            app: &tauri::AppHandle,
            metadata: &$crate::domain::services::common::ServiceMetadata,
        ) -> $crate::error::Result<()> {
            let install_dir = $install_dir;
            $crate::domain::services::common::download_singleton_binary(
                app, metadata, $service_id, &install_dir,
            )
            .await?;

            let verify_path = $verify_path;
            if !verify_path.exists() {
                return Err($crate::error::AppError::Download(format!(
                    "Extraction failed: {} not found at {}",
                    $verify_desc,
                    verify_path.display()
                )));
            }

            if $executable {
                $crate::infrastructure::set_executable(&verify_path)?;
            }

            Ok(())
        }

        pub async fn remove_installation() -> $crate::error::Result<()> {
            $crate::domain::services::common::remove_dirs(&[$($dir),+]).await
        }
    };
}
