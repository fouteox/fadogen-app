//! Node.js service layer — business logic and orchestration.

use std::collections::HashMap;

use sqlx::SqlitePool;

use super::download::{self, get_installed_patch_version};
use super::model::{NodeMetadata, NodeVersion};
use super::repository as node_repo;
use crate::domain::projects::repository::{ProjectRepository, SqliteProjectRepository};
use crate::domain::services::core::version::{self, VersionRemovalOps};
use crate::domain::services::error::{Result, ServiceError};
use crate::infra::error::InfraError;
use crate::infra::paths;
use crate::shared::event_emitter::EventEmitter;

/// Minimum supported version (versions before 16 are not available on ARM).
const MIN_SUPPORTED_VERSION: u32 = 16;

/// Node.js service holding shared state.
#[derive(Clone)]
pub struct NodeService {
    pool: SqlitePool,
}

impl NodeService {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }

    /// Builds the enriched list of Node.js versions with install/update status.
    pub async fn list_versions(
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
            return Err(InfraError::Download(format!("Node.js {} is not installed", major)).into());
        }

        node_repo::set_default_node_version(&self.pool, major).await?;
        crate::domain::services::core::markers::set_node_default(major)?;

        Ok(())
    }

    /// Updates an installed Node.js version to the latest patch by re-downloading.
    pub async fn update_version(&self, emitter: &EventEmitter, major: &str) -> Result<()> {
        let metadata = download::fetch_metadata().await?;
        if !metadata.contains_key(major) {
            return Err(ServiceError::InvalidInput(format!(
                "Node.js {} is not available",
                major
            )));
        }

        download::remove_node_binaries(major).await?;
        node_repo::unregister_node_version(&self.pool, major).await?;
        download::download_node_internal(emitter, &self.pool, major).await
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
        "Node"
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
            .await
            .map_err(|e| ServiceError::InvalidInput(e.to_string()))?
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
            .map_err(|e| ServiceError::InvalidInput(e.to_string()))
    }
}
