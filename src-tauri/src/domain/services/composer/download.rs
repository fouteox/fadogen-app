//! Composer download and update module.

use std::path::PathBuf;
use std::sync::Arc;

use log::debug;
use sqlx::SqlitePool;
use tokio::sync::RwLock;

use super::model::{ComposerMetadata, DISPLAY_NAME, SERVICE_ID};
use super::repository as composer_repo;
use crate::domain::services::core::companion::{CompanionState, CompanionTool};
use crate::domain::services::core::installable::{ExtractFn, Installable};
use crate::domain::services::error::Result;
use crate::infra::{
    BINARIES_BASE_URL, binary_download_url, extract_single_file_tar_gz, fetch_json, paths,
    temp_archive_path,
};

const DOWNLOAD_TIMEOUT: u64 = 120;

/// Fetches Composer metadata from server.
pub async fn fetch_metadata() -> Result<ComposerMetadata> {
    let url = format!("{}/metadata-composer.json", BINARIES_BASE_URL);
    debug!("[Composer Download] Fetching metadata from: {}", url);
    Ok(fetch_json(&url, DOWNLOAD_TIMEOUT).await?)
}

// =============================================================================
// CompanionTool implementation
// =============================================================================

/// Composer companion tool, attached to the PHP runtime.
pub struct ComposerCompanion {
    pool: SqlitePool,
    metadata: Arc<RwLock<Option<ComposerMetadata>>>,
}

impl ComposerCompanion {
    pub fn new(pool: SqlitePool, metadata: Arc<RwLock<Option<ComposerMetadata>>>) -> Self {
        Self { pool, metadata }
    }
}

impl Installable for ComposerCompanion {
    type Metadata = ComposerMetadata;

    fn service_id(&self) -> &str {
        SERVICE_ID
    }

    fn display_name(&self) -> &str {
        DISPLAY_NAME
    }

    fn download_url(&self, _version: &str, metadata: &ComposerMetadata) -> Result<String> {
        Ok(binary_download_url(&metadata.filename))
    }

    fn temp_archive_path(&self, _version: &str, _metadata: &ComposerMetadata) -> Result<PathBuf> {
        let bin_dir = paths::bin_dir()?;
        Ok(temp_archive_path(&bin_dir, SERVICE_ID, "composer.tar.gz"))
    }

    fn sha256(&self, _version: &str, metadata: &ComposerMetadata) -> Option<String> {
        Some(metadata.sha256.clone())
    }

    fn download_timeout(&self) -> u64 {
        DOWNLOAD_TIMEOUT
    }

    fn make_extract_fn(&self, _version: &str) -> Result<ExtractFn> {
        let dest = paths::bin_dir()?;
        Ok(Box::new(move |archive| {
            extract_single_file_tar_gz(archive, &dest, |name| name == "composer").map(|_| ())
        }))
    }

    async fn post_install(&self, _version: &str, metadata: &ComposerMetadata) -> Result<()> {
        let bin_dir = paths::bin_dir()?;
        let extracted = bin_dir.join("composer");
        let phar_path = paths::composer_phar_path()?;

        if phar_path.exists() {
            tokio::fs::remove_file(&phar_path).await?;
        }
        tokio::fs::rename(&extracted, &phar_path).await?;

        // Restore composer wrapper (overwritten by extraction)
        crate::domain::shell::reinstall_composer_wrapper()?;

        composer_repo::set_composer_version(&self.pool, &metadata.latest).await
    }
}

impl CompanionTool for ComposerCompanion {
    type MetadataError = crate::domain::services::error::ServiceError;

    fn metadata_cache(&self) -> &Arc<RwLock<Option<ComposerMetadata>>> {
        &self.metadata
    }

    fn get_latest<'a>(&self, metadata: &'a ComposerMetadata) -> &'a str {
        &metadata.latest
    }

    fn is_update(&self, installed: &str, latest: &str) -> bool {
        installed != latest
    }

    async fn fetch_metadata(&self) -> std::result::Result<ComposerMetadata, Self::MetadataError> {
        fetch_metadata().await
    }

    async fn get_state(&self) -> Result<CompanionState> {
        Ok(CompanionState {
            installed_version: composer_repo::get_installed_composer_version(&self.pool).await?,
            binary_exists: paths::composer_phar_path()?.exists(),
        })
    }
}
