//! PHP service layer — business logic and orchestration.

use std::collections::HashMap;
use std::sync::Arc;

use log::info;
use sqlx::SqlitePool;
use tokio::sync::RwLock;

use super::config;
use super::download::{self, get_installed_patch_version};
use super::manager;
use super::model::{
    DISPLAY_NAME, FpmStatus, PhpConfig, PhpRemoveResult, PhpVersion, PhpVersionMeta, RunningFpm,
};
use super::repository as php_repo;
use crate::domain::projects::repository::{ProjectRepository, SqliteProjectRepository};
use crate::domain::services::caddy;
use crate::domain::services::composer::download as composer_download;
use crate::domain::services::composer::model::{
    ComposerInfo, ComposerMetadata, DISPLAY_NAME as COMPOSER_DISPLAY_NAME,
};
use crate::domain::services::composer::repository as composer_repo;
use crate::domain::services::core::markers as version_markers;
use crate::domain::services::core::version::{self, VersionRemovalOps, VersionRemovalResult};
use crate::domain::services::error::{Result, ServiceError};
use crate::domain::settings::{model::DevMode, repository::get_dev_mode};
use crate::infra::download::DownloadProgress;
use crate::infra::{cache, paths};
use crate::shared::event_emitter::EventEmitter;

type CaddyRunning = Arc<RwLock<Option<caddy::RunningCaddy>>>;

const FPM_BASE_PORT: u16 = 9000;

/// Returns the TCP port for PHP-FPM for a specific version.
/// Schema: 9000 + version_short (e.g., 8.3 -> 9083, 8.4 -> 9084)
pub fn fpm_port(version: &str) -> Result<u16> {
    let short = paths::version_short(version);
    let num: u16 = short.parse().map_err(|_| {
        ServiceError::InvalidInput(format!(
            "Invalid PHP version '{}': cannot parse '{}' as port offset",
            version, short
        ))
    })?;
    FPM_BASE_PORT.checked_add(num).ok_or_else(|| {
        ServiceError::InvalidInput(format!(
            "Invalid PHP version '{}': port offset {} would overflow",
            version, num
        ))
    })
}

/// Returns the PHP-FPM listen address for a specific version.
pub fn fpm_address(version: &str) -> Result<String> {
    Ok(format!("127.0.0.1:{}", fpm_port(version)?))
}

/// PHP service holding shared runtime state.
#[derive(Clone)]
pub struct PhpService {
    pool: SqlitePool,
    running_fpm: Arc<RwLock<HashMap<String, RunningFpm>>>,
    pub(crate) metadata: Arc<RwLock<Option<HashMap<String, PhpVersionMeta>>>>,
    pub(crate) composer_metadata: Arc<RwLock<Option<ComposerMetadata>>>,
}

impl PhpService {
    pub fn new(pool: SqlitePool, running_fpm: Arc<RwLock<HashMap<String, RunningFpm>>>) -> Self {
        Self {
            pool,
            running_fpm,
            metadata: Arc::new(RwLock::new(None)),
            composer_metadata: Arc::new(RwLock::new(None)),
        }
    }

    /// Builds the enriched list of PHP versions with install/FPM/update status.
    ///
    /// `force_refresh=true` refetches from the server and warms the cache.
    pub async fn list_versions(&self, force_refresh: bool) -> Result<Vec<PhpVersion>> {
        let metadata = cache::get_or_fetch(
            &self.metadata,
            force_refresh,
            download::fetch_metadata,
            DISPLAY_NAME,
        )
        .await
        .unwrap_or_default();
        self.list_versions_with_metadata(&metadata).await
    }

    async fn list_versions_with_metadata(
        &self,
        metadata: &HashMap<String, PhpVersionMeta>,
    ) -> Result<Vec<PhpVersion>> {
        let default_version = php_repo::get_default_php_version(&self.pool).await?;
        let installed = php_repo::get_installed_php_versions(&self.pool).await?;
        let fpm_map = self.running_fpm.read().await;

        let available_versions: Vec<String> = metadata
            .iter()
            .filter(|(_, m)| !m.is_eol)
            .map(|(v, _)| v.clone())
            .collect();

        let all_versions = version::merge_versions(&installed, &available_versions);

        let mut versions = Vec::new();
        for v in &all_versions {
            let short = paths::version_short(v);
            let is_installed = installed.contains(v);

            let fpm_status = if !is_installed {
                FpmStatus::NotInstalled
            } else if fpm_map.contains_key(&short) {
                FpmStatus::Running
            } else {
                FpmStatus::Stopped
            };

            let (installed_patch, latest_patch, update_available) = if is_installed {
                let ip = get_installed_patch_version(v).await;
                let lp = metadata.get(v.as_str()).map(|m| m.latest.clone());
                version::compute_update_info(ip, lp)
            } else {
                (None, None, false)
            };

            versions.push(PhpVersion {
                version: v.clone(),
                short,
                is_default: v == &default_version,
                is_installed,
                fpm_status,
                installed_patch,
                latest_patch,
                update_available,
            });
        }

        Ok(versions)
    }

    /// Checks whether the application is running in native mode.
    async fn is_native_mode(&self) -> bool {
        get_dev_mode(&self.pool).await.unwrap_or_default() == DevMode::Native
    }

    /// Validates PHP configuration values.
    pub fn validate_config(php_config: &PhpConfig) -> Result<()> {
        if php_config.upload_max_filesize < 1 || php_config.upload_max_filesize > 8192 {
            return Err(ServiceError::InvalidInput(
                "upload_max_filesize must be between 1 and 8192 MB".to_string(),
            ));
        }
        if php_config.memory_limit < 1 || php_config.memory_limit > 8192 {
            return Err(ServiceError::InvalidInput(
                "memory_limit must be between 1 and 8192 MB".to_string(),
            ));
        }
        Ok(())
    }

    /// Updates PHP config and restarts FPM if running.
    pub async fn update_config(&self, version: &str, php_config: &PhpConfig) -> Result<()> {
        Self::validate_config(php_config)?;
        config::update_php_config(version, php_config)?;

        let short = paths::version_short(version);
        let is_running = {
            let fpm_map = self.running_fpm.read().await;
            fpm_map.contains_key(&short)
        };

        if is_running {
            info!("[PHP] Restarting PHP-FPM {} after config change", version);
            manager::stop_fpm_internal(version, self.running_fpm.clone()).await?;
            manager::start_fpm_internal(version, self.running_fpm.clone()).await?;
        }

        Ok(())
    }

    /// Removes a PHP version with full orchestration:
    /// cleanup binaries, migrate default, reset projects, reconcile Caddy.
    pub async fn remove_version(
        &self,
        version: &str,
        caddy_running: &CaddyRunning,
    ) -> Result<PhpRemoveResult> {
        let VersionRemovalResult {
            new_default,
            updated_projects,
        } = version::remove_version_orchestrated(self, &self.pool, version).await?;

        // PHP-specific post-removal: start FPM for new default + reconcile Caddy
        let native = self.is_native_mode().await;

        if let Some(ref new_ver) = new_default
            && native
        {
            manager::start_fpm_internal(new_ver, self.running_fpm.clone()).await?;
            caddy::regenerate_main_caddyfile(&self.pool).await?;
        }

        if (!updated_projects.is_empty() || new_default.is_some()) && native {
            caddy::reconcile_all_projects_internal(&self.pool).await?;
            caddy::reload_if_running(caddy_running).await?;
        }

        Ok(PhpRemoveResult {
            updated_projects,
            new_default,
        })
    }

    /// Returns metadata from cache, fetching once from network if not yet cached.
    async fn require_metadata(&self) -> Result<HashMap<String, PhpVersionMeta>> {
        cache::get_or_fetch_once(&self.metadata, download::fetch_metadata, DISPLAY_NAME)
            .await
            .ok_or_else(|| ServiceError::MetadataUnavailable(DISPLAY_NAME.into()))
    }

    /// Returns metadata, always force-refreshing from the network.
    async fn refresh_metadata(&self) -> Result<HashMap<String, PhpVersionMeta>> {
        cache::get_or_fetch(&self.metadata, true, download::fetch_metadata, DISPLAY_NAME)
            .await
            .ok_or_else(|| ServiceError::MetadataUnavailable(DISPLAY_NAME.into()))
    }

    /// Downloads a PHP version (uses cache if warm, fetches once otherwise).
    pub async fn download_version(
        &self,
        emitter: &EventEmitter,
        progress_fn: &impl Fn(&DownloadProgress),
        version: &str,
    ) -> Result<()> {
        let metadata = self.require_metadata().await?;
        download::download_php_internal(emitter, progress_fn, &self.pool, version, &metadata).await
    }

    /// Updates an installed PHP version to the latest patch by re-downloading.
    ///
    /// Force-refreshes metadata to get the latest patch version.
    pub async fn update_version(
        &self,
        emitter: &EventEmitter,
        progress_fn: &impl Fn(&DownloadProgress),
        version: &str,
    ) -> Result<()> {
        let metadata = self.refresh_metadata().await?;
        if !metadata.contains_key(version) {
            return Err(ServiceError::VersionNotFound {
                service: DISPLAY_NAME,
                version: version.to_string(),
            });
        }
        download::remove_php_binaries(version).await?;
        php_repo::unregister_php_version(&self.pool, version).await?;
        self.download_version(emitter, progress_fn, version).await
    }

    /// Returns Composer info (installed version, update availability).
    pub async fn get_composer_info(&self, force_refresh: bool) -> Result<ComposerInfo> {
        let installed = composer_repo::get_installed_composer_version(&self.pool).await?;
        let phar_exists = paths::composer_phar_path()?.exists();
        let is_installed = installed.is_some() && phar_exists;
        let installed_str = is_installed.then_some(installed.as_deref()).flatten();

        let (latest_version, update_available) = cache::check_for_update(
            installed_str,
            &self.composer_metadata,
            force_refresh,
            composer_download::fetch_metadata,
            COMPOSER_DISPLAY_NAME,
            |m| &m.latest,
            |v, latest| v != latest,
        )
        .await;

        Ok(ComposerInfo {
            version: installed.unwrap_or_default(),
            is_installed,
            latest_version,
            update_available,
        })
    }

    /// Installs or updates Composer (force-refreshes metadata).
    pub async fn download_or_update_composer(
        &self,
        emitter: &EventEmitter,
        progress_fn: &impl Fn(&DownloadProgress),
    ) -> Result<()> {
        let metadata = cache::get_or_fetch(
            &self.composer_metadata,
            true,
            composer_download::fetch_metadata,
            COMPOSER_DISPLAY_NAME,
        )
        .await
        .ok_or_else(|| ServiceError::MetadataUnavailable(COMPOSER_DISPLAY_NAME.into()))?;
        composer_download::download_composer_internal(emitter, progress_fn, &self.pool, &metadata)
            .await
    }

    /// Switches the default PHP version: updates DB/marker, starts FPM,
    /// reconciles Caddy configs.
    pub async fn switch_default(&self, version: &str, caddy_running: &CaddyRunning) -> Result<()> {
        php_repo::set_default_php_version(&self.pool, version).await?;
        version_markers::set_php_default(version)?;

        let short = paths::version_short(version);
        if !self.running_fpm.read().await.contains_key(&short) {
            manager::start_fpm_internal(version, self.running_fpm.clone()).await?;
        }

        if self.is_native_mode().await {
            caddy::regenerate_main_caddyfile(&self.pool).await?;
            caddy::reconcile_all_projects_internal(&self.pool).await?;
            caddy::reload_if_running(caddy_running).await?;
        }

        Ok(())
    }
}

impl VersionRemovalOps for PhpService {
    fn tool_name(&self) -> &'static str {
        DISPLAY_NAME
    }

    async fn is_installed(&self, pool: &SqlitePool, version: &str) -> Result<bool> {
        php_repo::is_php_version_installed(pool, version).await
    }

    async fn get_affected_project_ids(
        &self,
        pool: &SqlitePool,
        version: &str,
    ) -> Result<Vec<String>> {
        let repo = SqliteProjectRepository::new(pool.clone());
        Ok(repo
            .get_projects_by_php_version(version)
            .await?
            .into_iter()
            .map(|p| p.id)
            .collect())
    }

    async fn remove_binaries(&self, version: &str) -> Result<()> {
        download::remove_php_binaries(version).await
    }

    async fn unregister(&self, pool: &SqlitePool, version: &str) -> Result<()> {
        php_repo::unregister_php_version(pool, version).await
    }

    async fn get_current_default(&self, pool: &SqlitePool) -> Result<Option<String>> {
        Ok(Some(php_repo::get_default_php_version(pool).await?))
    }

    async fn pick_new_default(&self, pool: &SqlitePool) -> Result<Option<String>> {
        let installed = php_repo::get_installed_php_versions(pool).await?;
        Ok(installed.last().cloned())
    }

    async fn set_new_default(&self, pool: &SqlitePool, version: &str) -> Result<()> {
        php_repo::set_default_php_version(pool, version).await
    }

    fn set_default_marker(&self, version: &str) -> Result<()> {
        version_markers::set_php_default(version)
    }

    fn remove_default_marker(&self) -> Result<()> {
        version_markers::remove_marker("php")
    }

    async fn reset_projects(&self, pool: &SqlitePool, version: &str) -> Result<u64> {
        let repo = SqliteProjectRepository::new(pool.clone());
        repo.reset_projects_php_version(version)
            .await
            .map_err(ServiceError::from)
    }
}
