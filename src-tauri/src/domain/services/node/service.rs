//! Node.js service layer — business logic and orchestration.

use std::collections::HashMap;
use std::sync::Arc;

use sqlx::SqlitePool;
use tokio::sync::RwLock;

use super::download::{self, get_installed_patch_version};
use super::model::{DISPLAY_NAME, NodeMetadata, NodeVersion};
use super::repository as node_repo;
use crate::domain::projects::repository::{ProjectRepository, SqliteProjectRepository};
use crate::domain::services::bun::download as bun_download;
use crate::domain::services::bun::model::{BunInfo, BunMetadata, DISPLAY_NAME as BUN_DISPLAY_NAME};
use crate::domain::services::bun::repository as bun_repo;
use crate::domain::services::core::version::{self, VersionRemovalOps};
use crate::domain::services::error::{Result, ServiceError};
use crate::infra::download::DownloadProgress;
use crate::infra::error::InfraError;
use crate::infra::{cache, paths};
use crate::shared::event_emitter::EventEmitter;

/// Minimum supported version (versions before 16 are not available on ARM).
const MIN_SUPPORTED_VERSION: u32 = 16;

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

    /// Builds the enriched list of Node.js versions with install/update status.
    ///
    /// `force_refresh=true` refetches from the server and warms the cache.
    pub async fn list_versions(&self, force_refresh: bool) -> Result<Vec<NodeVersion>> {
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
        metadata: &HashMap<String, NodeMetadata>,
    ) -> Result<Vec<NodeVersion>> {
        let default_version = node_repo::get_default_node_version(&self.pool).await.ok();
        let installed = node_repo::get_installed_node_versions(&self.pool).await?;
        let installed_majors: Vec<String> = installed.iter().map(|(m, _)| m.clone()).collect();

        let available_versions = filter_available_versions(metadata);

        let all_versions = version::merge_versions_numeric(&installed_majors, &available_versions);

        let mut versions = Vec::new();
        for major in &all_versions {
            let is_installed = installed_majors.contains(major);

            let (installed_patch, latest_patch, update_available) = if is_installed {
                let ip = get_installed_patch_version(major).await;
                let lp = metadata.get(major.as_str()).map(|m| m.latest.clone());
                version::compute_update_info(ip, lp)
            } else {
                (None, None, false)
            };

            let (is_lts, is_eol) = metadata
                .get(major.as_str())
                .map(|m| (m.is_lts, m.is_eol))
                .unwrap_or((false, false));

            versions.push(NodeVersion {
                major: major.clone(),
                is_default: default_version.as_deref() == Some(major.as_str()),
                is_installed,
                installed_patch,
                latest_patch,
                update_available,
                is_lts,
                is_eol,
            });
        }

        Ok(versions)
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

        node_repo::set_default_node_version(&self.pool, major).await?;
        crate::domain::services::core::markers::set_node_default(major)?;

        Ok(())
    }

    /// Returns metadata from cache, fetching once from network if not yet cached.
    async fn require_metadata(&self) -> Result<HashMap<String, NodeMetadata>> {
        cache::get_or_fetch_once(&self.metadata, download::fetch_metadata, DISPLAY_NAME)
            .await
            .ok_or_else(|| ServiceError::MetadataUnavailable(DISPLAY_NAME.into()))
    }

    /// Returns metadata, always force-refreshing from the network.
    async fn refresh_metadata(&self) -> Result<HashMap<String, NodeMetadata>> {
        cache::get_or_fetch(&self.metadata, true, download::fetch_metadata, DISPLAY_NAME)
            .await
            .ok_or_else(|| ServiceError::MetadataUnavailable(DISPLAY_NAME.into()))
    }

    /// Downloads a Node.js version (uses cache if warm, fetches once otherwise).
    pub async fn download_version(
        &self,
        emitter: &EventEmitter,
        progress_fn: &impl Fn(&DownloadProgress),
        major: &str,
    ) -> Result<()> {
        let metadata = self.require_metadata().await?;
        download::download_node_internal(emitter, progress_fn, &self.pool, major, &metadata).await
    }

    /// Updates an installed Node.js version to the latest patch by re-downloading.
    ///
    /// Force-refreshes metadata to get the latest patch version.
    pub async fn update_version(
        &self,
        emitter: &EventEmitter,
        progress_fn: &impl Fn(&DownloadProgress),
        major: &str,
    ) -> Result<()> {
        let metadata = self.refresh_metadata().await?;
        if !metadata.contains_key(major) {
            return Err(ServiceError::VersionNotFound {
                service: DISPLAY_NAME,
                version: major.to_string(),
            });
        }
        download::remove_node_binaries(major).await?;
        node_repo::unregister_node_version(&self.pool, major).await?;
        self.download_version(emitter, progress_fn, major).await
    }

    /// Returns Bun info (installed version, update availability).
    pub async fn get_bun_info(&self, force_refresh: bool) -> Result<BunInfo> {
        let installed = bun_repo::get_installed_bun_version(&self.pool).await?;
        let binary_exists = paths::bun_binary_path()?.exists();
        let is_installed = installed.is_some() && binary_exists;
        let installed_str = is_installed.then_some(installed.as_deref()).flatten();

        let (latest_version, update_available) = cache::check_for_update(
            installed_str,
            &self.bun_metadata,
            force_refresh,
            bun_download::fetch_metadata,
            BUN_DISPLAY_NAME,
            |m| &m.latest,
            cache::is_update_available,
        )
        .await;

        Ok(BunInfo {
            version: installed.unwrap_or_default(),
            is_installed,
            latest_version,
            update_available,
        })
    }

    /// Installs or updates Bun (force-refreshes metadata).
    pub async fn download_or_update_bun(
        &self,
        emitter: &EventEmitter,
        progress_fn: &impl Fn(&DownloadProgress),
    ) -> Result<()> {
        let metadata = cache::get_or_fetch(
            &self.bun_metadata,
            true,
            bun_download::fetch_metadata,
            BUN_DISPLAY_NAME,
        )
        .await
        .ok_or_else(|| ServiceError::MetadataUnavailable(BUN_DISPLAY_NAME.into()))?;
        bun_download::download_bun_internal(emitter, progress_fn, &self.pool, &metadata).await
    }

    /// Removes a Node.js version with default migration and project cleanup.
    pub async fn remove_version(
        &self,
        major: &str,
    ) -> Result<Vec<crate::domain::projects::Project>> {
        let result = version::remove_version_orchestrated(self, &self.pool, major).await?;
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

impl VersionRemovalOps for NodeService {
    fn tool_name(&self) -> &'static str {
        DISPLAY_NAME
    }

    async fn is_installed(&self, pool: &SqlitePool, version: &str) -> Result<bool> {
        node_repo::is_node_version_installed(pool, version).await
    }

    async fn get_affected_project_ids(
        &self,
        pool: &SqlitePool,
        version: &str,
    ) -> Result<Vec<String>> {
        let repo = SqliteProjectRepository::new(pool.clone());
        Ok(repo
            .get_projects_by_node_version(version)
            .await?
            .into_iter()
            .map(|p| p.id)
            .collect())
    }

    async fn remove_binaries(&self, version: &str) -> Result<()> {
        download::remove_node_binaries(version).await
    }

    async fn unregister(&self, pool: &SqlitePool, version: &str) -> Result<()> {
        node_repo::unregister_node_version(pool, version).await
    }

    async fn get_current_default(&self, pool: &SqlitePool) -> Result<Option<String>> {
        Ok(node_repo::get_default_node_version(pool).await.ok())
    }

    async fn pick_new_default(&self, pool: &SqlitePool) -> Result<Option<String>> {
        let installed = node_repo::get_installed_node_versions(pool).await?;
        Ok(installed.first().map(|(major, _)| major.clone()))
    }

    async fn set_new_default(&self, pool: &SqlitePool, version: &str) -> Result<()> {
        node_repo::set_default_node_version(pool, version).await
    }

    fn set_default_marker(&self, version: &str) -> Result<()> {
        crate::domain::services::core::markers::set_node_default(version)
    }

    fn remove_default_marker(&self) -> Result<()> {
        crate::domain::services::core::markers::remove_marker("node")
    }

    async fn reset_projects(&self, pool: &SqlitePool, version: &str) -> Result<u64> {
        let repo = SqliteProjectRepository::new(pool.clone());
        repo.reset_projects_node_version(version)
            .await
            .map_err(ServiceError::from)
    }
}
