//! Shared traits and orchestration for versioned runtimes (PHP, Node.js).
//!
//! Mirrors the singleton pattern: a hierarchy of sub-traits (Interface Segregation)
//! combined into [`VersionedRuntimeOps`], with generic orchestration functions
//! that eliminate duplication across runtime services.

use std::fmt::Display;
use std::sync::Arc;

use log::info;
use serde::Serialize;
use tokio::sync::RwLock;

use crate::domain::projects::versions_file::sync_tool_versions_for_projects;
use crate::domain::services::core::installable::{self, Installable};
use crate::domain::services::core::markers;
use crate::domain::services::core::version::{self, VersionRemovalResult};
use crate::domain::services::error::{Result, ServiceError};
use crate::infra::cache;
use crate::shared::event_emitter::EventEmitter;
use crate::shared::events::{
    InstallPhase, emit_install_complete, emit_install_phase, emit_update_complete,
};

/// Parameters for [`RuntimeVersioning::build_version_info`].
pub struct VersionInfoParams {
    pub version: String,
    pub is_installed: bool,
    pub is_default: bool,
    pub installed_patch: Option<String>,
    pub latest_patch: Option<String>,
    pub update_available: bool,
}

// =============================================================================
// Sub-traits (Interface Segregation)
// =============================================================================

/// Runtime identity constants.
pub trait RuntimeIdentity: Send + Sync {
    /// Serializable version info returned to the frontend.
    type VersionInfo: Serialize + specta::Type;
    /// Cached metadata type (e.g., `HashMap<String, PhpVersionMeta>`).
    type Metadata: Clone + Default + Send + Sync;
    /// Error type for metadata fetch failures.
    type MetadataError: Display;

    fn service_id(&self) -> &'static str;
    fn display_name(&self) -> &'static str;
}

/// Persistence: installed versions, default version, registration.
pub trait RuntimeRepository: RuntimeIdentity {
    fn pool(&self) -> &sqlx::SqlitePool;
    async fn is_installed(&self, version: &str) -> Result<bool>;
    async fn get_installed_versions(&self) -> Result<Vec<String>>;
    async fn get_default_version(&self) -> Result<Option<String>>;
    /// Persists the default version and writes its shell marker.
    async fn set_default_version(&self, version: &str) -> Result<()>;
    async fn register_version(&self, version: &str, metadata: &Self::Metadata) -> Result<()>;
    async fn unregister_version(&self, version: &str) -> Result<()>;
}

/// Metadata caching and remote fetch.
pub trait RuntimeMetadata: RuntimeIdentity {
    fn metadata_cache(&self) -> &Arc<RwLock<Option<Self::Metadata>>>;
    async fn fetch_metadata_remote(
        &self,
    ) -> std::result::Result<Self::Metadata, Self::MetadataError>;
    /// Whether `metadata` contains a downloadable entry for `version`.
    fn metadata_contains(&self, metadata: &Self::Metadata, version: &str) -> bool;
    /// Returns the latest patch version for `version` from metadata.
    fn get_latest_patch(&self, version: &str, metadata: &Self::Metadata) -> Option<String>;
    /// Returns available (non-EOL) versions from metadata.
    fn filter_available(&self, metadata: &Self::Metadata) -> Vec<String>;
}

/// Binary removal and version introspection.
pub trait RuntimeBinaryOps: RuntimeIdentity {
    /// Removes binaries from disk (not the DB entry).
    async fn remove_binaries(&self, version: &str) -> Result<()>;
    /// Installed patch version (e.g., "8.4.17" or "22.21.0").
    async fn get_installed_patch(&self, version: &str) -> Option<String>;
    /// SHA-256 of the archive the installed version was extracted from.
    async fn get_installed_archive(&self, version: &str) -> Option<String>;
}

/// Version listing with runtime-specific context.
pub trait RuntimeVersioning: RuntimeIdentity {
    /// Extra context for building version info (e.g., FPM status map for PHP, `()` for Node).
    type ListContext: Send;

    async fn list_context(&self) -> Self::ListContext;
    fn build_version_info(
        &self,
        ctx: &Self::ListContext,
        params: VersionInfoParams,
    ) -> Self::VersionInfo;
}

/// Version removal: affected projects and default migration.
///
/// Requires [`RuntimeRepository`] (provides `pool()` and `service_id()`)
/// so that default implementations can dispatch via [`SqliteProjectRepository`].
///
/// [`SqliteProjectRepository`]: crate::domain::projects::repository::SqliteProjectRepository
pub trait RuntimeRemoval: RuntimeRepository {
    async fn pick_new_default(&self) -> Result<Option<String>>;

    async fn get_affected_project_ids(&self, version: &str) -> Result<Vec<String>> {
        let repo =
            crate::domain::projects::repository::SqliteProjectRepository::new(self.pool().clone());
        Ok(repo
            .get_projects_by_tool_version(self.service_id(), version)
            .await?
            .into_iter()
            .map(|p| p.id)
            .collect())
    }

    async fn reset_projects(&self, version: &str) -> Result<u64> {
        let repo =
            crate::domain::projects::repository::SqliteProjectRepository::new(self.pool().clone());
        Ok(repo
            .reset_projects_tool_version(self.service_id(), version)
            .await?)
    }
}

/// Super-trait combining all sub-traits (auto-implemented).
pub trait VersionedRuntimeOps:
    RuntimeRepository
    + RuntimeMetadata
    + Installable<Metadata = <Self as RuntimeIdentity>::Metadata>
    + RuntimeBinaryOps
    + RuntimeVersioning
    + RuntimeRemoval
{
}

impl<T> VersionedRuntimeOps for T where
    T: RuntimeRepository
        + RuntimeMetadata
        + Installable<Metadata = <Self as RuntimeIdentity>::Metadata>
        + RuntimeBinaryOps
        + RuntimeVersioning
        + RuntimeRemoval
{
}

// =============================================================================
// Orchestration functions
// =============================================================================

/// Returns metadata from cache, fetching once from network if not yet cached.
pub async fn require_metadata<S: VersionedRuntimeOps>(
    s: &S,
) -> Result<<S as RuntimeIdentity>::Metadata> {
    cache::get_or_fetch_once(
        s.metadata_cache(),
        || s.fetch_metadata_remote(),
        RuntimeIdentity::display_name(s),
    )
    .await
    .ok_or_else(|| ServiceError::MetadataUnavailable(RuntimeIdentity::display_name(s).into()))
}

/// Returns metadata, always force-refreshing from the network.
pub async fn refresh_metadata<S: VersionedRuntimeOps>(
    s: &S,
) -> Result<<S as RuntimeIdentity>::Metadata> {
    cache::get_or_fetch(
        s.metadata_cache(),
        true,
        || s.fetch_metadata_remote(),
        RuntimeIdentity::display_name(s),
    )
    .await
    .ok_or_else(|| ServiceError::MetadataUnavailable(RuntimeIdentity::display_name(s).into()))
}

/// Downloads and installs a version.
///
/// Pipeline: emit Requested → check installed → validate metadata →
/// delegate to [`installable::download_and_install`].
pub async fn download_version<S: VersionedRuntimeOps>(
    s: &S,
    emitter: &EventEmitter,
    version: &str,
    metadata: &<S as RuntimeIdentity>::Metadata,
) -> Result<()> {
    let service_id = RuntimeIdentity::service_id(s);
    let display = RuntimeIdentity::display_name(s);

    emit_install_phase(emitter, service_id, InstallPhase::Requested);

    // Check already installed
    if let Some(binary_path) = Installable::expected_binary_path(s, version)
        && s.is_installed(version).await?
        && binary_path.exists()
    {
        return Err(ServiceError::AlreadyInstalled(format!(
            "{} {}",
            display, version
        )));
    }

    // Validate version in metadata
    if !s.metadata_contains(metadata, version) {
        return Err(ServiceError::VersionNotFound {
            service: display,
            version: version.to_string(),
        });
    }

    installable::download_and_install(s, emitter, version, metadata).await?;
    emit_install_complete(emitter, service_id);
    Ok(())
}

/// Updates an installed version by re-downloading with fresh metadata.
pub async fn update_version<S: VersionedRuntimeOps>(
    s: &S,
    emitter: &EventEmitter,
    version: &str,
) -> Result<()> {
    let metadata = refresh_metadata(s).await?;
    if !s.metadata_contains(&metadata, version) {
        return Err(ServiceError::VersionNotFound {
            service: RuntimeIdentity::display_name(s),
            version: version.to_string(),
        });
    }

    // Re-download over the existing install. Extraction only touches the version
    // directory after a successful download + checksum verification and
    // overwrites it in place, so a failed update (network, 5xx, bad checksum)
    // leaves the previous working install intact, no destructive upfront
    // removal. `register_version` is an upsert, so no prior `unregister` either.
    emit_install_phase(
        emitter,
        RuntimeIdentity::service_id(s),
        InstallPhase::Requested,
    );
    installable::download_and_install(s, emitter, version, &metadata).await?;
    emit_update_complete(emitter, RuntimeIdentity::service_id(s));
    Ok(())
}

/// Returns the default version, or an error if none is set.
pub async fn get_default_version<S: VersionedRuntimeOps>(s: &S) -> Result<String> {
    s.get_default_version().await?.ok_or_else(|| {
        ServiceError::InvalidInput(format!(
            "No default {} version set",
            RuntimeIdentity::display_name(s)
        ))
    })
}

/// Returns available (non-EOL) versions from remote metadata.
pub async fn get_available_versions<S: VersionedRuntimeOps>(s: &S) -> Result<Vec<String>> {
    let metadata = require_metadata(s).await?;
    Ok(s.filter_available(&metadata))
}

/// Lists all versions with install/update status.
pub async fn list_versions<S: VersionedRuntimeOps>(
    s: &S,
    force_refresh: bool,
) -> Result<Vec<S::VersionInfo>> {
    let metadata = cache::get_or_fetch(
        s.metadata_cache(),
        force_refresh,
        || s.fetch_metadata_remote(),
        RuntimeIdentity::display_name(s),
    )
    .await
    .unwrap_or_default();

    let installed = s.get_installed_versions().await?;
    let default_version = s.get_default_version().await?;
    let available = s.filter_available(&metadata);
    let all_versions = version::merge_versions(&installed, &available);
    let ctx = s.list_context().await;

    let mut versions = Vec::new();
    for v in &all_versions {
        let is_installed = installed.contains(v);

        let (installed_patch, latest_patch, update_available) = if is_installed {
            let ip = RuntimeBinaryOps::get_installed_patch(s, v).await;
            let lp = s.get_latest_patch(v, &metadata);
            let archives = version::Archives {
                installed: RuntimeBinaryOps::get_installed_archive(s, v).await,
                published: Installable::sha256(s, v, &metadata),
            };
            version::compute_update_info(ip, lp, archives)
        } else {
            (None, None, false)
        };

        versions.push(s.build_version_info(
            &ctx,
            VersionInfoParams {
                version: v.clone(),
                is_installed,
                is_default: default_version.as_deref() == Some(v.as_str()),
                installed_patch,
                latest_patch,
                update_available,
            },
        ));
    }

    Ok(versions)
}

/// Removes a version with full orchestration:
/// verify installed → collect affected projects → remove binaries + DB →
/// migrate default (markers) → reset projects → sync .tool-versions.
pub async fn remove_version<S: VersionedRuntimeOps>(
    s: &S,
    version: &str,
) -> Result<VersionRemovalResult> {
    let tool = RuntimeIdentity::display_name(s);
    let service_id = RuntimeIdentity::service_id(s);
    let pool = s.pool();

    info!("[{tool} Remove] Removing {tool} {version}...");

    if !s.is_installed(version).await? {
        return Err(ServiceError::InvalidInput(format!(
            "{} {} is not installed",
            tool, version
        )));
    }

    let installed = s.get_installed_versions().await?;
    if installed.len() <= 1 {
        return Err(ServiceError::InvalidInput(format!(
            "Cannot remove the last installed {} version",
            tool
        )));
    }

    let affected_project_ids = s.get_affected_project_ids(version).await?;
    let current_default = s.get_default_version().await?;

    RuntimeBinaryOps::remove_binaries(s, version).await?;
    s.unregister_version(version).await?;

    let is_default = current_default.as_deref() == Some(version);
    let new_default = if is_default {
        if let Some(new_ver) = s.pick_new_default().await? {
            info!("[{tool} Remove] Default {version} removed, migrating to {new_ver}");
            s.set_default_version(&new_ver).await?;
            Some(new_ver)
        } else {
            info!("[{tool} Remove] No versions left, removing default marker");
            markers::remove_marker(service_id)?;
            None
        }
    } else {
        None
    };

    let reset_count = s.reset_projects(version).await?;
    let (updated_projects, tool_version_file_failures) = if reset_count > 0 {
        info!("[{tool} Remove] Reset {reset_count} project(s) from {tool} {version} to default");
        sync_tool_versions_for_projects(pool, affected_project_ids, &format!("{tool} Remove")).await
    } else {
        (Vec::new(), Vec::new())
    };

    info!("[{tool} Remove] {tool} {version} removed successfully");

    Ok(VersionRemovalResult {
        new_default,
        updated_projects,
        tool_version_file_failures,
    })
}
