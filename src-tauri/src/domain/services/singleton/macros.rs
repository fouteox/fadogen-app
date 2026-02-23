//! Macros for singleton service trait implementation and download generation.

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
        impl $crate::domain::services::singleton::SingletonIdentity for $Ops {
            type Config = $Config;

            fn service_id(&self) -> $crate::domain::services::core::ServiceId {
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
            ) -> $crate::domain::services::error::Result<$Config> {
                $build
            }
        }
    };

    // Internal: SingletonRepository
    (@repository $Ops:ident, $Config:ty) => {
        impl $crate::domain::services::singleton::SingletonRepository for $Ops {
            async fn is_installed(&self, pool: &sqlx::SqlitePool) -> $crate::domain::services::error::Result<bool> {
                repository::is_installed(pool).await
            }

            async fn get_config(
                &self,
                pool: &sqlx::SqlitePool,
            ) -> $crate::domain::services::error::Result<Option<$Config>> {
                repository::get_config(pool).await
            }

            async fn register(
                &self,
                pool: &sqlx::SqlitePool,
                config: &$Config,
            ) -> $crate::domain::services::error::Result<()> {
                repository::register(pool, config).await
            }

            async fn unregister(&self, pool: &sqlx::SqlitePool) -> $crate::domain::services::error::Result<()> {
                repository::unregister(pool).await
            }

            async fn update_config_db(
                &self,
                pool: &sqlx::SqlitePool,
                port: u16,
                auto_start: bool,
            ) -> $crate::domain::services::error::Result<()> {
                repository::update_config(pool, port, auto_start).await
            }

            async fn update_version_db(
                &self,
                pool: &sqlx::SqlitePool,
                version: &str,
            ) -> $crate::domain::services::error::Result<()> {
                repository::update_version(pool, version).await
            }
        }
    };

    // Internal: SingletonDownloader
    (@downloader $Ops:ident) => {
        impl $crate::domain::services::singleton::SingletonDownloader for $Ops {
            async fn fetch_metadata(
                &self,
            ) -> $crate::domain::services::error::Result<$crate::domain::services::singleton::ServiceMetadata> {
                download::fetch_metadata().await
            }

            async fn download_and_extract(
                &self,
                emitter: &$crate::shared::event_emitter::EventEmitter,
                meta: &$crate::domain::services::singleton::ServiceMetadata,
            ) -> $crate::domain::services::error::Result<()> {
                download::download_and_extract(emitter, meta).await
            }

            async fn remove_installation(&self) -> $crate::domain::services::error::Result<()> {
                download::remove_installation().await
            }
        }
    };

    // Internal: SingletonProcess
    (@process $Ops:ident, $start:path, $stop:path) => {
        impl $crate::domain::services::singleton::SingletonProcess for $Ops {
            async fn start_process(
                &self,
                emitter: $crate::shared::event_emitter::EventEmitter,
                pool: &sqlx::SqlitePool,
                running: std::sync::Arc<
                    tokio::sync::RwLock<Option<$crate::domain::services::singleton::RunningSingleton>>,
                >,
                logs: std::sync::Arc<parking_lot::RwLock<std::collections::VecDeque<String>>>,
            ) -> $crate::domain::services::error::Result<()> {
                $start(emitter, pool, running, logs).await
            }

            async fn stop_process(
                &self,
                running: std::sync::Arc<
                    tokio::sync::RwLock<Option<$crate::domain::services::singleton::RunningSingleton>>,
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
        impl $crate::domain::services::singleton::SingletonHooks for $Ops {}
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
        impl $crate::domain::services::singleton::SingletonHooks for $Ops {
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
        pub async fn fetch_metadata() -> $crate::domain::services::error::Result<$crate::domain::services::singleton::ServiceMetadata> {
            let platform = $crate::infra::paths::platform_name();
            let arch = $crate::infra::paths::arch_name();
            let url = format!(
                "{}/metadata-{}-{}-{}.json",
                $crate::infra::BINARIES_BASE_URL,
                $service_id.as_str(),
                platform,
                arch
            );
            log::debug!("[{}] Fetching metadata from {}", $service_id.display_name(), url);
            Ok($crate::infra::fetch_json(&url, 300).await?)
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
            emitter: &$crate::shared::event_emitter::EventEmitter,
            metadata: &$crate::domain::services::singleton::ServiceMetadata,
        ) -> $crate::domain::services::error::Result<()> {
            let install_dir = $install_dir;
            $crate::domain::services::singleton::download_singleton_binary(
                emitter, metadata, $service_id, &install_dir,
            )
            .await?;

            let verify_path = $verify_path;
            if !verify_path.exists() {
                return Err($crate::infra::error::InfraError::Download(format!(
                    "Extraction failed: {} not found at {}",
                    $verify_desc,
                    verify_path.display()
                )).into());
            }

            if $executable {
                $crate::infra::set_executable(&verify_path)?;
            }

            Ok(())
        }

        pub async fn remove_installation() -> $crate::domain::services::error::Result<()> {
            $crate::domain::services::singleton::remove_dirs(&[$($dir),+]).await
        }
    };
}
