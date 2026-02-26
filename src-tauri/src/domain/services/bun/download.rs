//! Bun download and update module.

use std::path::PathBuf;
use std::sync::Arc;

use log::{debug, info};
use sqlx::SqlitePool;
use tokio::sync::RwLock;

use super::model::{BunMetadata, DISPLAY_NAME, GitHubRelease, SERVICE_ID};
use super::repository as bun_repo;
use crate::domain::services::core::companion::{CompanionState, CompanionTool};
use crate::domain::services::core::installable::{ExtractFn, Installable};
use crate::domain::services::error::Result;
use crate::infra::error::InfraError;
use crate::infra::{cache, create_download_client, extract_single_file_zip, paths};

const GITHUB_API_URL: &str = "https://api.github.com/repos/oven-sh/bun/releases/latest";

/// Returns the Bun archive name for current platform.
fn archive_name() -> &'static str {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        "bun-darwin-aarch64.zip"
    }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    {
        "bun-darwin-x64.zip"
    }
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    {
        "bun-linux-aarch64.zip"
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        "bun-linux-x64.zip"
    }
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        "bun-windows-x64.zip"
    }
    #[cfg(not(any(
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "aarch64"),
        all(target_os = "linux", target_arch = "x86_64"),
        all(target_os = "windows", target_arch = "x86_64"),
    )))]
    {
        compile_error!("Unsupported platform for Bun")
    }
}

/// Fetches Bun metadata from GitHub releases.
pub async fn fetch_metadata() -> Result<BunMetadata> {
    debug!("[Bun Download] Fetching metadata from GitHub...");

    let client = create_download_client(30)?;
    let response: GitHubRelease = client
        .get(GITHUB_API_URL)
        .header("Accept", "application/vnd.github.v3+json")
        .send()
        .await
        .map_err(|e| InfraError::Download(format!("Failed to fetch Bun metadata: {}", e)))?
        .json()
        .await
        .map_err(|e| InfraError::Download(format!("Failed to parse Bun metadata: {}", e)))?;

    // tag_name is "bun-v1.2.3", extract version
    let version = response
        .tag_name
        .strip_prefix("bun-v")
        .unwrap_or(&response.tag_name)
        .to_string();

    debug!("[Bun Download] Latest version: {}", version);

    Ok(BunMetadata { latest: version })
}

// =============================================================================
// CompanionTool implementation
// =============================================================================

/// Bun companion tool, attached to the Node.js runtime.
pub struct BunCompanion {
    pool: SqlitePool,
    metadata: Arc<RwLock<Option<BunMetadata>>>,
}

impl BunCompanion {
    pub fn new(pool: SqlitePool, metadata: Arc<RwLock<Option<BunMetadata>>>) -> Self {
        Self { pool, metadata }
    }
}

impl Installable for BunCompanion {
    type Metadata = BunMetadata;

    fn service_id(&self) -> &str {
        SERVICE_ID
    }

    fn display_name(&self) -> &str {
        DISPLAY_NAME
    }

    fn download_url(&self, _version: &str, _metadata: &BunMetadata) -> Result<String> {
        Ok(format!(
            "https://github.com/oven-sh/bun/releases/latest/download/{}",
            archive_name()
        ))
    }

    fn temp_archive_path(&self, _version: &str, _metadata: &BunMetadata) -> Result<PathBuf> {
        let bin_dir = paths::bin_dir()?;
        Ok(bin_dir.join("bun-downloading.zip"))
    }

    fn make_extract_fn(&self, _version: &str) -> Result<ExtractFn> {
        let dest = paths::bin_dir()?;
        let binary_name = if cfg!(windows) { "bun.exe" } else { "bun" };
        Ok(Box::new(move |archive| {
            extract_single_file_zip(archive, &dest, |name| {
                name.ends_with(&format!("/{}", binary_name)) || name == binary_name
            })
            .map(|path| {
                info!("[Bun] Extracted to: {}", path.display());
            })
            .map_err(|e| InfraError::Download(e.to_string()))
        }))
    }

    async fn post_install(&self, _version: &str, metadata: &BunMetadata) -> Result<()> {
        bun_repo::set_bun_version(&self.pool, &metadata.latest).await
    }
}

impl CompanionTool for BunCompanion {
    type MetadataError = crate::domain::services::error::ServiceError;

    fn metadata_cache(&self) -> &Arc<RwLock<Option<BunMetadata>>> {
        &self.metadata
    }

    fn get_latest<'a>(&self, metadata: &'a BunMetadata) -> &'a str {
        &metadata.latest
    }

    fn is_update(&self, installed: &str, latest: &str) -> bool {
        cache::is_update_available(installed, latest)
    }

    async fn fetch_metadata(&self) -> std::result::Result<BunMetadata, Self::MetadataError> {
        fetch_metadata().await
    }

    async fn get_state(&self) -> Result<CompanionState> {
        Ok(CompanionState {
            installed_version: bun_repo::get_installed_bun_version(&self.pool).await?,
            binary_exists: paths::bun_binary_path()?.exists(),
        })
    }
}

/// Removes Bun installation.
pub async fn remove_bun_internal(pool: &SqlitePool) -> Result<()> {
    info!("[Bun] Removing...");

    let bun_path = paths::bun_binary_path()?;
    if bun_path.exists() {
        tokio::fs::remove_file(&bun_path).await?;
        info!("[Bun] Binary removed: {}", bun_path.display());
    }

    bun_repo::remove_bun_version(pool).await?;

    info!("[Bun] Removed successfully");
    Ok(())
}
