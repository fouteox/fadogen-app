//! PHP service layer, business logic and orchestration.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use log::info;
use sqlx::SqlitePool;
use tokio::sync::RwLock;

use super::config;
use super::download::{self, get_installed_patch_version};
use super::manager;
use super::model::{
    DISPLAY_NAME, FpmStatus, PhpConfig, PhpRemoveResult, PhpVersion, PhpVersionMeta, RunningFpm,
    SERVICE_ID, serves_install,
};
use super::repository as php_repo;
use crate::domain::services::caddy;
use crate::domain::services::composer::download::ComposerCompanion;
use crate::domain::services::composer::model::ComposerMetadata;
use crate::domain::services::core::companion::{self, CompanionToolInfo};
use crate::domain::services::core::installable::{ExtractFn, Installable};
use crate::domain::services::core::versioned_runtime::{
    self, RuntimeBinaryOps, RuntimeIdentity, RuntimeMetadata, RuntimeRemoval, RuntimeRepository,
    RuntimeVersioning,
};
use crate::domain::services::error::{Result, ServiceError};
use crate::infra::error::InfraError;
use crate::infra::{archive_extension_from_filename, binary_download_url, paths};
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

    /// Lists PHP versions (delegates to generic orchestration).
    pub async fn list_versions(&self, force_refresh: bool) -> Result<Vec<PhpVersion>> {
        versioned_runtime::list_versions(self, force_refresh).await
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

    /// Validates and writes the PHP configuration of `version`. The processes
    /// that read it at their start pick it up once the caller restarts them,
    /// PHP-FPM through [`Self::restart_fpm_if_running`].
    pub async fn update_config(&self, version: &str, php_config: &PhpConfig) -> Result<()> {
        Self::validate_config(php_config)?;
        config::update_php_config(version, php_config)
    }

    /// Stops and starts the PHP-FPM of `version` when it runs: a running
    /// master and its workers keep the binary, the extensions and the php.ini
    /// they started with. A version whose FPM does not run needs nothing.
    pub async fn restart_fpm_if_running(&self, version: &str, reason: &str) -> Result<()> {
        let short = paths::version_short(version);
        if !self.running_fpm.read().await.contains_key(&short) {
            return Ok(());
        }
        info!("[PHP] Restarting PHP-FPM {version} after {reason}");
        manager::stop_fpm_internal(version, self.running_fpm.clone()).await?;
        manager::start_fpm_internal(version, self.running_fpm.clone()).await
    }

    /// Removes a PHP version with full orchestration + PHP-specific post-removal
    /// (FPM for new default, Caddy reconciliation).
    pub async fn remove_version(
        &self,
        version: &str,
        caddy_running: &CaddyRunning,
    ) -> Result<PhpRemoveResult> {
        let result = versioned_runtime::remove_version(self, version).await?;

        if let Some(ref new_ver) = result.new_default {
            manager::start_fpm_internal(new_ver, self.running_fpm.clone()).await?;
            caddy::regenerate_main_caddyfile(&self.pool).await?;
        }

        if !result.updated_projects.is_empty() || result.new_default.is_some() {
            caddy::reconcile_all_projects_internal(&self.pool).await?;
            caddy::reload_if_running(caddy_running).await?;
        }

        Ok(PhpRemoveResult {
            updated_projects: result.updated_projects,
            new_default: result.new_default,
            tool_version_file_failures: result.tool_version_file_failures,
        })
    }

    /// Downloads a PHP version (delegates to generic orchestration).
    pub async fn download_version(&self, emitter: &EventEmitter, version: &str) -> Result<()> {
        let metadata = versioned_runtime::require_metadata(self).await?;
        versioned_runtime::download_version(self, emitter, version, &metadata).await
    }

    /// Updates an installed PHP version (delegates to generic orchestration).
    ///
    /// A FrankenPHP the version installed on demand follows it: the one the
    /// catalogue pairs with the version takes its place first. A FrankenPHP
    /// that cannot be fetched then fails the update before PHP changes, so
    /// the update reads as failed only while nothing was replaced, and the
    /// next attempt replaces both. A FrankenPHP replaced before a PHP that
    /// failed runs on its own PHP, which needs nothing from the other.
    ///
    /// The processes running on the version keep the replaced PHP until the
    /// caller restarts them, PHP-FPM through [`Self::restart_fpm_if_running`].
    /// A failed update replaced nothing, so they are left as they run.
    pub async fn update_version(&self, emitter: &EventEmitter, version: &str) -> Result<()> {
        if super::frankenphp::is_installed(version) {
            super::frankenphp::refresh(emitter, version).await?;
        }
        versioned_runtime::update_version(self, emitter, version).await
    }

    /// Returns Composer info (installed version, update availability).
    pub async fn get_composer_info(&self, force_refresh: bool) -> Result<CompanionToolInfo> {
        companion::companion_info(&self.composer_companion(), force_refresh).await
    }

    /// Installs or updates Composer (force-refreshes metadata).
    pub async fn download_or_update_composer(&self, emitter: &EventEmitter) -> Result<()> {
        companion::install_or_update(&self.composer_companion(), emitter).await
    }

    fn composer_companion(&self) -> ComposerCompanion {
        ComposerCompanion::new(self.pool.clone(), self.composer_metadata.clone())
    }

    /// Switches the default PHP version: updates DB/marker, starts FPM,
    /// reconciles Caddy configs. None of it is gated on a mode: the default
    /// version's FPM runs whatever the projects run in (ADR 0025).
    pub async fn switch_default(&self, version: &str, caddy_running: &CaddyRunning) -> Result<()> {
        self.set_default_version(version).await?;

        // The default version's FPM runs whatever the projects' modes are,
        // and the Proxy local serves its phpinfo block in every case
        // (ADR 0025): no mode gates these.
        let short = paths::version_short(version);
        if !self.running_fpm.read().await.contains_key(&short) {
            manager::start_fpm_internal(version, self.running_fpm.clone()).await?;
        }
        caddy::regenerate_main_caddyfile(&self.pool).await?;
        caddy::reconcile_all_projects_internal(&self.pool).await?;
        caddy::reload_if_running(caddy_running).await?;

        Ok(())
    }
}

// =============================================================================
// VersionedRuntime trait implementations
// =============================================================================

impl RuntimeIdentity for PhpService {
    type VersionInfo = PhpVersion;
    type Metadata = HashMap<String, PhpVersionMeta>;
    type MetadataError = ServiceError;

    fn service_id(&self) -> &'static str {
        SERVICE_ID
    }
    fn display_name(&self) -> &'static str {
        DISPLAY_NAME
    }
}

impl RuntimeRepository for PhpService {
    fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    async fn is_installed(&self, version: &str) -> Result<bool> {
        php_repo::is_php_version_installed(&self.pool, version).await
    }

    async fn get_installed_versions(&self) -> Result<Vec<String>> {
        php_repo::get_installed_php_versions(&self.pool).await
    }

    async fn get_default_version(&self) -> Result<Option<String>> {
        Ok(Some(php_repo::get_default_php_version(&self.pool).await?))
    }

    async fn set_default_version(&self, version: &str) -> Result<()> {
        php_repo::set_default_php_version(&self.pool, version).await?;
        crate::domain::services::core::markers::set_default(SERVICE_ID, version)?;
        Ok(())
    }

    async fn register_version(&self, version: &str, metadata: &Self::Metadata) -> Result<()> {
        // The installed patch equals the metadata's latest for that minor: that
        // is exactly the archive we download/extract. Persist it so listings
        // never need to spawn `php -v` to recover it.
        let published = metadata.get(version);
        php_repo::register_php_version(
            &self.pool,
            version,
            published.map(|m| m.latest.as_str()),
            published.map(|m| m.sha256.as_str()),
        )
        .await
    }

    async fn unregister_version(&self, version: &str) -> Result<()> {
        php_repo::unregister_php_version(&self.pool, version).await
    }
}

impl RuntimeMetadata for PhpService {
    fn metadata_cache(&self) -> &Arc<RwLock<Option<Self::Metadata>>> {
        &self.metadata
    }

    async fn fetch_metadata_remote(
        &self,
    ) -> std::result::Result<Self::Metadata, Self::MetadataError> {
        download::fetch_metadata().await
    }

    fn metadata_contains(&self, metadata: &Self::Metadata, version: &str) -> bool {
        serves_install(metadata, version)
    }

    fn get_latest_patch(&self, version: &str, metadata: &Self::Metadata) -> Option<String> {
        metadata.get(version).map(|m| m.latest.clone())
    }

    fn filter_available(&self, metadata: &Self::Metadata) -> Vec<String> {
        metadata
            .iter()
            .filter(|(_, m)| !m.is_eol)
            .map(|(v, _)| v.clone())
            .collect()
    }
}

impl Installable for PhpService {
    type Metadata = HashMap<String, PhpVersionMeta>;

    fn service_id(&self) -> &str {
        SERVICE_ID
    }

    fn display_name(&self) -> &str {
        DISPLAY_NAME
    }

    fn download_url(&self, version: &str, metadata: &Self::Metadata) -> Result<String> {
        let version_meta = metadata.get(version).ok_or_else(|| {
            InfraError::Download(format!("PHP {} not found in metadata", version))
        })?;
        if version_meta.is_eol {
            return Err(InfraError::Download(format!(
                "PHP {} is end-of-life and not available",
                version
            ))
            .into());
        }
        Ok(binary_download_url(&version_meta.filename))
    }

    fn temp_archive_path(&self, version: &str, metadata: &Self::Metadata) -> Result<PathBuf> {
        let bin_dir = paths::bin_dir()?;
        let ext = metadata
            .get(version)
            .map(|m| archive_extension_from_filename(&m.filename))
            .unwrap_or_else(|| paths::archive_extension());
        Ok(bin_dir.join(format!("php-{}-downloading.{}", version, ext)))
    }

    fn sha256(&self, version: &str, metadata: &Self::Metadata) -> Option<String> {
        metadata.get(version).map(|m| m.sha256.clone())
    }

    fn expected_binary_path(&self, version: &str) -> Option<PathBuf> {
        paths::php_binary_path(version, paths::php_sapi_type()).ok()
    }

    fn make_extract_fn(&self, _version: &str) -> Result<ExtractFn> {
        let bin_dir = paths::bin_dir()?;
        Ok(Box::new(move |archive| {
            download::extract_archive(archive, &bin_dir)
                .map_err(|e| InfraError::Download(e.to_string()))
        }))
    }

    async fn post_install(&self, version: &str, metadata: &Self::Metadata) -> Result<()> {
        config::ensure_php_ini(version)?;
        self.register_version(version, metadata).await?;
        Ok(())
    }
}

impl RuntimeBinaryOps for PhpService {
    /// Stops the version's PHP-FPM first: dropping a running `php-fpm` child
    /// does not kill it on Unix, so it would keep its port and its PID file.
    /// Files that cannot be removed leave the version installed, and its
    /// PHP-FPM serving.
    async fn remove_binaries(&self, version: &str) -> Result<()> {
        let short = paths::version_short(version);
        let served = self.running_fpm.read().await.contains_key(&short);
        if served {
            manager::stop_fpm_internal(version, self.running_fpm.clone()).await?;
        }
        let removed = download::remove_php_binaries(version).await;
        if removed.is_err()
            && served
            && let Err(e) = manager::start_fpm_internal(version, self.running_fpm.clone()).await
        {
            log::warn!("[PHP] PHP-FPM {version} did not start again after a failed removal: {e}");
        }
        removed
    }

    async fn get_installed_patch(&self, version: &str) -> Option<String> {
        // Fast path: patch persisted at install time (or backfilled previously).
        if let Ok(Some(patch)) = php_repo::get_installed_php_patch(&self.pool, version).await {
            return Some(patch);
        }
        // Lazy backfill: bundled default and legacy rows have no stored patch.
        // Resolve it once from the binary, persist it, then never spawn again.
        let patch = get_installed_patch_version(version).await?;
        if let Err(e) = php_repo::set_installed_php_patch(&self.pool, version, &patch).await {
            log::warn!("[PHP] Failed to persist installed patch for {version}: {e}");
        }
        Some(patch)
    }

    async fn get_installed_archive(&self, version: &str) -> Option<String> {
        match php_repo::get_installed_php_archive(&self.pool, version).await {
            Ok(archive) => archive,
            Err(e) => {
                log::warn!("[PHP] Failed to read the installed archive of {version}: {e}");
                None
            }
        }
    }
}

impl RuntimeVersioning for PhpService {
    /// Snapshot of running FPM version shorts (e.g., "84", "83").
    type ListContext = std::collections::HashSet<String>;

    async fn list_context(&self) -> Self::ListContext {
        self.running_fpm.read().await.keys().cloned().collect()
    }

    fn build_version_info(
        &self,
        running_shorts: &Self::ListContext,
        params: versioned_runtime::VersionInfoParams,
    ) -> PhpVersion {
        let short = paths::version_short(&params.version);
        let fpm_status = if !params.is_installed {
            FpmStatus::NotInstalled
        } else if running_shorts.contains(&short) {
            FpmStatus::Running
        } else {
            FpmStatus::Stopped
        };

        PhpVersion {
            version: params.version,
            short,
            is_default: params.is_default,
            is_installed: params.is_installed,
            fpm_status,
            installed_patch: params.installed_patch,
            latest_patch: params.latest_patch,
            update_available: params.update_available,
        }
    }
}

impl RuntimeRemoval for PhpService {
    async fn pick_new_default(&self) -> Result<Option<String>> {
        let installed = php_repo::get_installed_php_versions(&self.pool).await?;
        Ok(installed.last().cloned())
    }
}

impl PhpService {
    /// The default the removal would migrate to if `version`, the current
    /// default, were removed: the greatest remaining installed version,
    /// mirroring [`Self::pick_new_default`] but computed WITHOUT removing
    /// anything, so the Container guard can validate the successor before
    /// the destructive removal (review of PR #63).
    pub async fn removal_successor(&self, version: &str) -> Result<Option<String>> {
        let installed = php_repo::get_installed_php_versions(&self.pool).await?;
        Ok(installed.into_iter().rev().find(|v| v != version))
    }
}
