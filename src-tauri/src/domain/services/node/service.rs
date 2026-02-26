//! Node.js service layer — business logic and orchestration.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use sqlx::SqlitePool;
use tokio::sync::RwLock;

use super::download::{self, get_installed_patch_version};
use super::model::{DISPLAY_NAME, NodeMetadata, NodeVersion, SERVICE_ID};
use super::repository as node_repo;
use crate::domain::services::bun::download::BunCompanion;
use crate::domain::services::bun::model::BunMetadata;
use crate::domain::services::core::companion::{self, CompanionToolInfo};
use crate::domain::services::core::installable::{ExtractFn, Installable};
use crate::domain::services::core::version;
use crate::domain::services::core::versioned_runtime::{
    self, RuntimeBinaryOps, RuntimeIdentity, RuntimeMetadata, RuntimeRemoval, RuntimeRepository,
    RuntimeVersioning,
};
use crate::domain::services::error::{Result, ServiceError};
use crate::infra::error::InfraError;
use crate::infra::paths;
use crate::shared::event_emitter::EventEmitter;

/// Minimum supported version (versions before 16 are not available on ARM).
const MIN_SUPPORTED_VERSION: u32 = 16;

const NODEJS_DIST_URL: &str = "https://nodejs.org/dist";

/// Node.js service holding shared state.
#[derive(Clone)]
pub struct NodeService {
    pool: SqlitePool,
    pub(crate) metadata: Arc<RwLock<Option<HashMap<String, NodeMetadata>>>>,
    pub(crate) bun_metadata: Arc<RwLock<Option<BunMetadata>>>,
}

impl NodeService {
    pub fn new(pool: SqlitePool) -> Self {
        Self {
            pool,
            metadata: Arc::new(RwLock::new(None)),
            bun_metadata: Arc::new(RwLock::new(None)),
        }
    }

    /// Lists Node.js versions (delegates to generic orchestration).
    pub async fn list_versions(&self, force_refresh: bool) -> Result<Vec<NodeVersion>> {
        versioned_runtime::list_versions(self, force_refresh).await
    }

    /// Sets the default Node.js version after validation.
    pub async fn set_default(&self, major: &str) -> Result<()> {
        let node_path = paths::node_binary_path(major)?;
        if !node_path.exists() {
            return Err(InfraError::Download(format!(
                "{} {} is not installed",
                DISPLAY_NAME, major
            ))
            .into());
        }

        self.set_default_version(major).await?;
        Ok(())
    }

    /// Downloads a Node.js version (delegates to generic orchestration).
    pub async fn download_version(&self, emitter: &EventEmitter, major: &str) -> Result<()> {
        let metadata = versioned_runtime::require_metadata(self).await?;
        versioned_runtime::download_version(self, emitter, major, &metadata).await
    }

    /// Updates an installed Node.js version (delegates to generic orchestration).
    pub async fn update_version(&self, emitter: &EventEmitter, major: &str) -> Result<()> {
        versioned_runtime::update_version(self, emitter, major).await
    }

    /// Returns Bun info (installed version, update availability).
    pub async fn get_bun_info(&self, force_refresh: bool) -> Result<CompanionToolInfo> {
        companion::companion_info(&self.bun_companion(), force_refresh).await
    }

    /// Installs or updates Bun (force-refreshes metadata).
    pub async fn download_or_update_bun(&self, emitter: &EventEmitter) -> Result<()> {
        companion::install_or_update(&self.bun_companion(), emitter).await
    }

    fn bun_companion(&self) -> BunCompanion {
        BunCompanion::new(self.pool.clone(), self.bun_metadata.clone())
    }

    /// Removes a Node.js version with default migration and project cleanup.
    pub async fn remove_version(
        &self,
        major: &str,
    ) -> Result<Vec<crate::domain::projects::Project>> {
        let result = versioned_runtime::remove_version(self, major).await?;
        Ok(result.updated_projects)
    }
}

/// Filters available versions from metadata by minimum supported version.
pub fn filter_available_versions(metadata: &HashMap<String, NodeMetadata>) -> Vec<String> {
    metadata
        .keys()
        .filter(|v| v.parse::<u32>().unwrap_or(0) >= MIN_SUPPORTED_VERSION)
        .cloned()
        .collect()
}

// =============================================================================
// VersionedRuntime trait implementations
// =============================================================================

impl RuntimeIdentity for NodeService {
    type VersionInfo = NodeVersion;
    type Metadata = HashMap<String, NodeMetadata>;
    type MetadataError = ServiceError;

    fn service_id(&self) -> &'static str {
        SERVICE_ID
    }
    fn display_name(&self) -> &'static str {
        DISPLAY_NAME
    }
}

impl RuntimeRepository for NodeService {
    fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    async fn is_installed(&self, version: &str) -> Result<bool> {
        node_repo::is_node_version_installed(&self.pool, version).await
    }

    async fn get_installed_versions(&self) -> Result<Vec<String>> {
        let versions = node_repo::get_installed_node_versions(&self.pool).await?;
        Ok(versions.into_iter().map(|(major, _)| major).collect())
    }

    async fn get_default_version(&self) -> Result<Option<String>> {
        Ok(node_repo::get_default_node_version(&self.pool).await.ok())
    }

    async fn set_default_version(&self, version: &str) -> Result<()> {
        node_repo::set_default_node_version(&self.pool, version).await?;
        crate::domain::services::core::markers::set_default(SERVICE_ID, version)?;
        Ok(())
    }

    async fn register_version(&self, version: &str, metadata: &Self::Metadata) -> Result<()> {
        let minor = metadata
            .get(version)
            .map(|m| m.latest.clone())
            .unwrap_or_else(|| format!("{}.0.0", version));
        let is_first = node_repo::get_installed_node_versions(&self.pool)
            .await?
            .is_empty();
        node_repo::register_node_version(&self.pool, version, &minor, is_first).await
    }

    async fn unregister_version(&self, version: &str) -> Result<()> {
        node_repo::unregister_node_version(&self.pool, version).await
    }
}

impl RuntimeMetadata for NodeService {
    fn metadata_cache(&self) -> &Arc<RwLock<Option<Self::Metadata>>> {
        &self.metadata
    }

    async fn fetch_metadata_remote(
        &self,
    ) -> std::result::Result<Self::Metadata, Self::MetadataError> {
        download::fetch_metadata().await
    }

    fn metadata_contains(&self, metadata: &Self::Metadata, version: &str) -> bool {
        metadata.contains_key(version)
    }

    fn get_latest_patch(&self, version: &str, metadata: &Self::Metadata) -> Option<String> {
        metadata.get(version).map(|m| m.latest.clone())
    }

    fn filter_available(&self, metadata: &Self::Metadata) -> Vec<String> {
        filter_available_versions(metadata)
    }
}

impl Installable for NodeService {
    type Metadata = HashMap<String, NodeMetadata>;

    fn service_id(&self) -> &str {
        SERVICE_ID
    }

    fn display_name(&self) -> &str {
        DISPLAY_NAME
    }

    fn download_url(&self, version: &str, metadata: &Self::Metadata) -> Result<String> {
        let version_meta = metadata.get(version).ok_or_else(|| {
            InfraError::Download(format!("Node.js {} not found in metadata", version))
        })?;
        let latest = &version_meta.latest;
        let archive = download::archive_name(latest);
        Ok(format!("{}/v{}/{}", NODEJS_DIST_URL, latest, archive))
    }

    fn temp_archive_path(&self, version: &str, _metadata: &Self::Metadata) -> Result<PathBuf> {
        let node_dir = paths::bin_dir()?;
        Ok(node_dir.join(format!(
            "node-{}-downloading.{}",
            version,
            paths::archive_extension()
        )))
    }

    fn expected_binary_path(&self, version: &str) -> Option<PathBuf> {
        paths::node_binary_path(version).ok()
    }

    fn make_extract_fn(&self, version: &str) -> Result<ExtractFn> {
        let dest = paths::bin_dir()?;
        let dest_name = paths::node_version_name(version);
        Ok(Box::new(move |archive| {
            download::extract_archive(archive, &dest, &dest_name)
                .map_err(|e| InfraError::Download(e.to_string()))
        }))
    }

    async fn post_install(&self, version: &str, metadata: &Self::Metadata) -> Result<()> {
        self.register_version(version, metadata).await?;

        let is_first = node_repo::get_installed_node_versions(&self.pool)
            .await?
            .len()
            == 1;
        if is_first {
            self.set_default_version(version).await?;
        }

        Ok(())
    }
}

impl RuntimeBinaryOps for NodeService {
    async fn remove_binaries(&self, version: &str) -> Result<()> {
        download::remove_node_binaries(version).await
    }

    async fn get_installed_patch(&self, version: &str) -> Option<String> {
        get_installed_patch_version(version).await
    }
}

impl RuntimeVersioning for NodeService {
    type ListContext = ();

    async fn list_context(&self) -> Self::ListContext {}

    fn merge_versions(&self, installed: &[String], available: &[String]) -> Vec<String> {
        version::merge_versions_numeric(installed, available)
    }

    fn build_version_info(
        &self,
        _ctx: &Self::ListContext,
        params: versioned_runtime::VersionInfoParams<'_, Self::Metadata>,
    ) -> NodeVersion {
        let (is_lts, is_eol) = params
            .metadata
            .and_then(|m| m.get(&params.version))
            .map(|m| (m.is_lts, m.is_eol))
            .unwrap_or((false, false));

        NodeVersion {
            major: params.version,
            is_default: params.is_default,
            is_installed: params.is_installed,
            installed_patch: params.installed_patch,
            latest_patch: params.latest_patch,
            update_available: params.update_available,
            is_lts,
            is_eol,
        }
    }
}

impl RuntimeRemoval for NodeService {
    async fn pick_new_default(&self) -> Result<Option<String>> {
        let installed = node_repo::get_installed_node_versions(&self.pool).await?;
        Ok(installed.first().map(|(major, _)| major.clone()))
    }
}
