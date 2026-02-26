//! Node.js download and extraction module.
//!
//! Handles:
//! - Extraction of bundled Node.js archive at first launch
//! - Download of additional Node.js versions
//! - Removal of Node.js versions

use std::collections::HashMap;
use std::path::Path;

use log::{debug, info};
use sqlx::SqlitePool;

use super::model::{EndOfLifeAPIResponse, NodeMetadata, SERVICE_ID};
use super::repository as node_repo;
use crate::domain::services::error::Result;
use crate::infra::error::InfraError;
use crate::infra::{DOWNLOAD_TIMEOUT, fetch_json, paths, set_executable};

const ENDOFLIFE_API_URL: &str = "https://endoflife.date/api/v1/products/nodejs";

/// Returns the Node.js archive name for the current platform.
pub fn archive_name(version: &str) -> String {
    let platform = if cfg!(target_os = "macos") {
        "darwin"
    } else if cfg!(target_os = "windows") {
        "win"
    } else {
        "linux"
    };

    let arch = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x64"
    };

    let ext = if cfg!(windows) { "zip" } else { "tar.gz" };

    format!("node-v{}-{}-{}.{}", version, platform, arch, ext)
}

/// [`BundledRuntime`] implementation for first-launch Node.js extraction.
pub struct BundledNode {
    pub version: String,
}

impl crate::domain::services::core::bundled::BundledRuntime for BundledNode {
    fn label(&self) -> &'static str {
        "Node"
    }

    fn bundled_version(&self) -> &str {
        &self.version
    }

    fn check_binary_path(&self) -> Result<std::path::PathBuf> {
        Ok(paths::node_binary_path(&self.version)?)
    }

    fn archive_resource_name(&self) -> String {
        format!(
            "resources/node-{}.{}",
            self.version,
            paths::archive_extension()
        )
    }

    fn make_extract_fn(&self) -> crate::domain::services::core::bundled::ExtractFn {
        let version = self.version.clone();
        Box::new(move |archive, dest| {
            let dest_name = paths::node_version_name(&version);
            extract_archive(archive, dest, &dest_name)
                .map_err(|e| InfraError::Download(e.to_string()))
        })
    }

    async fn register_if_needed(&self, pool: &SqlitePool) -> Result<()> {
        let minor = get_installed_patch_version(&self.version)
            .await
            .unwrap_or_else(|| format!("{}.0.0", self.version));

        if !node_repo::is_node_version_installed(pool, &self.version).await? {
            let is_first = node_repo::get_installed_node_versions(pool)
                .await?
                .is_empty();
            node_repo::register_node_version(pool, &self.version, &minor, is_first).await?;
            if is_first {
                node_repo::set_default_node_version(pool, &self.version).await?;
                crate::domain::services::core::markers::set_default(SERVICE_ID, &self.version)?;
            }
        }
        Ok(())
    }
}

/// Extracts an archive (tar.gz or zip) to a destination directory.
pub fn extract_archive(archive_path: &Path, dest_dir: &Path, major: &str) -> Result<()> {
    std::fs::create_dir_all(dest_dir)?;

    let version_dir = crate::infra::extract_archive(archive_path, dest_dir, major, true)?;

    let bin_dir = version_dir.join("bin");
    if bin_dir.exists() {
        for entry in std::fs::read_dir(&bin_dir)?.flatten() {
            let path = entry.path();
            if path.is_file() {
                set_executable(&path)?;
            }
        }
    }

    Ok(())
}

/// Fetches available Node.js versions from endoflife.date API.
pub async fn fetch_metadata() -> Result<HashMap<String, NodeMetadata>> {
    debug!(
        "[Node Download] Fetching metadata from: {}",
        ENDOFLIFE_API_URL
    );

    let api_response: EndOfLifeAPIResponse =
        fetch_json(ENDOFLIFE_API_URL, DOWNLOAD_TIMEOUT).await?;

    Ok(api_response
        .result
        .releases
        .into_iter()
        .map(|release| {
            (
                release.name.clone(),
                NodeMetadata {
                    major: release.name,
                    latest: release.latest.name,
                    is_lts: release.is_lts,
                    is_eol: release.is_eol,
                },
            )
        })
        .collect())
}

/// Returns the installed patch version for a Node.js version (e.g., "22.21.0").
pub async fn get_installed_patch_version(major: &str) -> Option<String> {
    let node_binary = paths::node_binary_path(major).ok()?;
    crate::domain::services::core::version::get_installed_patch_from_binary(
        node_binary,
        &["--version"],
        |stdout| stdout.trim().strip_prefix('v').map(|s| s.to_string()),
    )
    .await
}

/// Removes Node.js binaries only (not the database entry).
pub async fn remove_node_binaries(major: &str) -> Result<()> {
    info!("[Node Remove] Removing Node.js {} binaries...", major);

    let version_dir = paths::node_version_dir(major)?;
    if tokio::fs::try_exists(&version_dir).await.unwrap_or(false) {
        tokio::fs::remove_dir_all(&version_dir).await?;
    }

    info!("[Node Remove] Node.js {} binaries removed", major);
    Ok(())
}
