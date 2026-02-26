//! Macros for singleton service trait implementation and download generation.

/// Implements singleton sub-traits (`SingletonIdentity`, `SingletonRepository`,
/// `SingletonBinaryOps`, `SingletonProcess`, `SingletonHooks`) for a service.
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

    // Internal: SingletonBinaryOps
    (@binary_ops $Ops:ident) => {
        impl $crate::domain::services::singleton::SingletonBinaryOps for $Ops {
            async fn fetch_metadata(
                &self,
            ) -> $crate::domain::services::error::Result<$crate::domain::services::singleton::ServiceMetadata> {
                download::fetch_metadata().await
            }

            async fn remove_installation(&self) -> $crate::domain::services::error::Result<()> {
                download::remove_installation().await
            }
        }
    };

    // Internal: SingletonProcess
    (@process $Ops:ident, $service_id:expr, $start:path) => {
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
                $crate::domain::services::core::process::stop_service(running, $service_id).await;
            }
        }
    };

    // Simple form (no hooks) — Reverb, Typesense
    (
        $Ops:ident, $Config:ty, $service_id:expr, $default_port:expr,
        build_config: |$v:ident, $p:ident, $a:ident| $build:expr,
        start_fn: $start:path
    ) => {
        $crate::singleton_ops_impl!(@identity $Ops, $Config, $service_id, $default_port,
            build_config: |$v, $p, $a| $build);
        $crate::singleton_ops_impl!(@repository $Ops, $Config);
        $crate::singleton_ops_impl!(@binary_ops $Ops);
        $crate::singleton_ops_impl!(@process $Ops, $service_id, $start);
        impl $crate::domain::services::singleton::SingletonHooks for $Ops {}
    };

    // Hooks form — Garage (custom handle_auto_start, post_start, on_port_changed)
    (
        $Ops:ident, $Config:ty, $service_id:expr, $default_port:expr,
        build_config: |$v:ident, $p:ident, $a:ident| $build:expr,
        start_fn: $start:path,
        hooks: { $($hook:item)* }
    ) => {
        $crate::singleton_ops_impl!(@identity $Ops, $Config, $service_id, $default_port,
            build_config: |$v, $p, $a| $build);
        $crate::singleton_ops_impl!(@repository $Ops, $Config);
        $crate::singleton_ops_impl!(@binary_ops $Ops);
        $crate::singleton_ops_impl!(@process $Ops, $service_id, $start);
        impl $crate::domain::services::singleton::SingletonHooks for $Ops {
            $($hook)*
        }
    };
}

/// Generates `fetch_metadata` and `remove_installation` for singleton service download modules.
///
/// Two forms:
/// - **`platform_specific`** (Garage, Typesense): generates `fetch_metadata` + `remove_installation`.
/// - **`custom`** (Reverb): caller provides its own `fetch_metadata`; macro only generates
///   `remove_installation`.
#[macro_export]
macro_rules! singleton_download {
    // Platform-specific metadata URL (Garage, Typesense)
    (platform_specific {
        service: $service_id:expr,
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

        $crate::singleton_download!(@shared remove_dirs: [$($dir),+]);
    };

    // Custom fetch_metadata provided by caller; macro only generates remove_installation
    (custom {
        remove_dirs: [$($dir:expr),+ $(,)?] $(,)?
    }) => {
        $crate::singleton_download!(@shared remove_dirs: [$($dir),+]);
    };

    // Internal: shared remove_installation
    (@shared remove_dirs: [$($dir:expr),+]) => {
        pub async fn remove_installation() -> $crate::domain::services::error::Result<()> {
            $crate::domain::services::singleton::remove_dirs(&[$($dir),+]).await
        }
    };
}

/// Implements [`Installable`] for a singleton Ops type.
///
/// Invoked in `commands/services/` modules where the Ops type is defined.
/// Parameters mirror `singleton_download!` but operate on the Ops struct.
#[macro_export]
macro_rules! singleton_installable {
    (
        $Ops:ident,
        service: $service_id:expr,
        install_dir: $install_dir:expr,
        verify_path: $verify_path:expr,
        executable: $executable:expr $(,)?
    ) => {
        impl $crate::domain::services::core::installable::Installable for $Ops {
            type Metadata = $crate::domain::services::singleton::ServiceMetadata;

            fn service_id(&self) -> &str {
                $service_id.as_str()
            }

            fn display_name(&self) -> &str {
                $service_id.display_name()
            }

            fn download_url(
                &self,
                _version: &str,
                metadata: &Self::Metadata,
            ) -> $crate::domain::services::error::Result<String> {
                Ok($crate::infra::binary_download_url(&metadata.filename))
            }

            fn temp_archive_path(
                &self,
                _version: &str,
                metadata: &Self::Metadata,
            ) -> $crate::domain::services::error::Result<std::path::PathBuf> {
                let install_dir: std::path::PathBuf =
                    (|| -> $crate::domain::services::error::Result<std::path::PathBuf> {
                        Ok($install_dir)
                    })()?;
                let parent = install_dir.parent().ok_or_else(|| {
                    $crate::infra::error::InfraError::Path(format!(
                        "{}: install path has no parent",
                        $service_id.display_name()
                    ))
                })?;
                Ok($crate::infra::temp_archive_path(
                    parent,
                    $service_id.as_str(),
                    &metadata.filename,
                ))
            }

            fn sha256(&self, _version: &str, metadata: &Self::Metadata) -> Option<String> {
                Some(metadata.sha256.clone())
            }

            fn make_extract_fn(
                &self,
                _version: &str,
            ) -> $crate::domain::services::core::installable::ExtractFn {
                let install_dir: std::path::PathBuf =
                    match (|| -> $crate::domain::services::error::Result<std::path::PathBuf> {
                        Ok($install_dir)
                    })() {
                        Ok(p) => p,
                        Err(e) => {
                            return Box::new(move |_| {
                                Err($crate::infra::error::InfraError::Path(e.to_string()))
                            });
                        }
                    };
                let Some(parent) = install_dir.parent() else {
                    return Box::new(move |_| {
                        Err($crate::infra::error::InfraError::Path(format!(
                            "{}: install path has no parent",
                            $service_id.display_name()
                        )))
                    });
                };
                let parent = parent.to_path_buf();
                let dir_name = $service_id.as_str().to_string();
                Box::new(move |archive| {
                    $crate::infra::extract_archive(archive, &parent, &dir_name, false).map(|_| ())
                })
            }

            fn expected_binary_path(&self, _version: &str) -> Option<std::path::PathBuf> {
                (|| -> $crate::domain::services::error::Result<std::path::PathBuf> {
                    Ok($verify_path)
                })()
                .ok()
            }

            async fn post_install(
                &self,
                _version: &str,
                _metadata: &Self::Metadata,
            ) -> $crate::domain::services::error::Result<()> {
                if $executable {
                    let verify_path: std::path::PathBuf =
                        (|| -> $crate::domain::services::error::Result<std::path::PathBuf> {
                            Ok($verify_path)
                        })()?;
                    $crate::infra::set_executable(&verify_path)?;
                }
                Ok(())
            }
        }
    };
}
