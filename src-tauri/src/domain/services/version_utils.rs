//! Shared utilities for versioned tool management (PHP, Node.js).
//!
//! Deduplicates version merging, update detection, and removal orchestration
//! patterns shared between PHP and Node.js services.

use std::collections::BTreeSet;

use log::info;
use sqlx::SqlitePool;

use crate::domain::projects::versions_file::sync_tool_versions_for_projects;
use crate::domain::projects::Project;
use crate::error::Result;
use crate::infrastructure::cache;

/// Merges installed and available versions into a sorted, deduplicated list.
pub fn merge_versions(installed: &[String], available: &[String]) -> Vec<String> {
    let set: BTreeSet<&str> = installed
        .iter()
        .chain(available)
        .map(|s| s.as_str())
        .collect();
    set.into_iter().map(|s| s.to_string()).collect()
}

/// Merges installed and available versions, sorted by numeric key.
pub fn merge_versions_numeric(installed: &[String], available: &[String]) -> Vec<String> {
    let set: BTreeSet<&str> = installed
        .iter()
        .chain(available)
        .map(|s| s.as_str())
        .collect();
    let mut result: Vec<String> = set.into_iter().map(|s| s.to_string()).collect();
    result.sort_by_cached_key(|v| v.parse::<u32>().unwrap_or(0));
    result
}

/// Computes update information for an installed version.
///
/// Returns `(installed_patch, latest_patch, update_available)`.
pub fn compute_update_info(
    installed_patch: Option<String>,
    latest_patch: Option<String>,
) -> (Option<String>, Option<String>, bool) {
    let update_available = match (&installed_patch, &latest_patch) {
        (Some(i), Some(l)) => cache::is_update_available(i, l),
        _ => false,
    };
    (installed_patch, latest_patch, update_available)
}

/// Result of a version removal operation.
pub struct VersionRemovalResult {
    pub new_default: Option<String>,
    pub updated_projects: Vec<Project>,
}

/// Operations specific to each versioned tool (PHP, Node.js).
///
/// Implemented by service structs to provide tool-specific behavior
/// while sharing the common removal workflow via [`remove_version_orchestrated`].
pub trait VersionRemovalOps {
    fn tool_name(&self) -> &'static str;

    async fn is_installed(&self, pool: &SqlitePool, version: &str) -> Result<bool>;
    async fn get_affected_project_ids(
        &self,
        pool: &SqlitePool,
        version: &str,
    ) -> Result<Vec<String>>;
    async fn remove_binaries(&self, version: &str) -> Result<()>;
    async fn unregister(&self, pool: &SqlitePool, version: &str) -> Result<()>;
    async fn get_current_default(&self, pool: &SqlitePool) -> Result<Option<String>>;
    async fn pick_new_default(&self, pool: &SqlitePool) -> Result<Option<String>>;
    async fn set_new_default(&self, pool: &SqlitePool, version: &str) -> Result<()>;
    fn set_default_marker(&self, version: &str) -> Result<()>;
    fn remove_default_marker(&self) -> Result<()>;
    async fn reset_projects(&self, pool: &SqlitePool, version: &str) -> Result<u64>;
}

/// Orchestrates version removal for any versioned tool.
///
/// Steps:
/// 1. Verify installed
/// 2. Collect affected projects
/// 3. Remove binaries + DB entry
/// 4. Migrate default if needed
/// 5. Reset projects
/// 6. Sync .tool-versions
pub async fn remove_version_orchestrated(
    ops: &impl VersionRemovalOps,
    pool: &SqlitePool,
    version: &str,
) -> Result<VersionRemovalResult> {
    let tool = ops.tool_name();
    info!("[{tool} Remove] Removing {tool} {version}...");

    // 1. Verify installed
    if !ops.is_installed(pool, version).await? {
        return Err(crate::error::AppError::InvalidInput(format!(
            "{} {} is not installed",
            tool, version
        )));
    }

    // 2. Collect affected projects before removal
    let affected_project_ids = ops.get_affected_project_ids(pool, version).await?;

    // 3. Check current default before removal
    let current_default = ops.get_current_default(pool).await?;

    // 4. Remove binaries + DB entry
    ops.remove_binaries(version).await?;
    ops.unregister(pool, version).await?;

    // 5. Migrate default if this was the default version
    let is_default = current_default.as_deref() == Some(version);
    let new_default = if is_default {
        if let Some(new_ver) = ops.pick_new_default(pool).await? {
            info!("[{tool} Remove] Default version {version} removed, migrating to {new_ver}");
            ops.set_new_default(pool, &new_ver).await?;
            ops.set_default_marker(&new_ver)?;
            Some(new_ver)
        } else {
            info!("[{tool} Remove] No versions left, removing default marker");
            ops.remove_default_marker()?;
            None
        }
    } else {
        None
    };

    // 6. Reset projects + sync .tool-versions
    let reset_count = ops.reset_projects(pool, version).await?;
    let updated_projects = if reset_count > 0 {
        info!(
            "[{tool} Remove] Reset {reset_count} project(s) from {tool} {version} to default"
        );
        sync_tool_versions_for_projects(pool, affected_project_ids, &format!("{tool} Remove"))
            .await
    } else {
        Vec::new()
    };

    info!("[{tool} Remove] {tool} {version} removed successfully");

    Ok(VersionRemovalResult {
        new_default,
        updated_projects,
    })
}
