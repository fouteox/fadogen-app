//! Composer download and update module.

use super::model::{ComposerMetadata, SERVICE_ID};
use super::repository as composer_repo;
use crate::domain::services::error::Result;
use crate::infra::download::DownloadProgress;
use crate::infra::error::InfraError;
use crate::infra::{
    BINARIES_BASE_URL, archive_extension_from_filename, create_download_client,
    download_with_progress, fetch_json, paths, spawn_extract_cleanup, verify_sha256,
};
use crate::shared::event_emitter::EventEmitter;
use crate::shared::events::{InstallPhase, emit_install_phase};
use flate2::read::GzDecoder;
use log::{debug, info};
use sqlx::SqlitePool;
use std::fs::File;
use std::path::Path;

const DOWNLOAD_TIMEOUT: u64 = 120;

/// Fetches Composer metadata from server.
pub async fn fetch_metadata() -> Result<ComposerMetadata> {
    let url = format!("{}/metadata-composer.json", BINARIES_BASE_URL);
    debug!("[Composer Download] Fetching metadata from: {}", url);
    Ok(fetch_json(&url, DOWNLOAD_TIMEOUT).await?)
}

/// Downloads and installs/updates Composer.
pub async fn download_composer_internal(
    emitter: &EventEmitter,
    progress_fn: &impl Fn(&DownloadProgress),
    pool: &SqlitePool,
    metadata: &ComposerMetadata,
) -> Result<()> {
    info!("[Composer Download] Starting...");

    emit_install_phase(emitter, SERVICE_ID, InstallPhase::Requested);

    let url = format!("{}/{}", BINARIES_BASE_URL, metadata.filename);

    info!(
        "[Composer Download] Downloading version {}...",
        metadata.latest
    );

    emit_install_phase(emitter, SERVICE_ID, InstallPhase::Downloading);

    let bin_dir = paths::bin_dir()?;
    tokio::fs::create_dir_all(&bin_dir).await?;
    let actual_extension = archive_extension_from_filename(&metadata.filename);
    let temp_archive = bin_dir.join(format!("composer-downloading.{}", actual_extension));

    let client = create_download_client(DOWNLOAD_TIMEOUT)?;
    download_with_progress(progress_fn, &client, &url, &temp_archive, None).await?;

    verify_sha256(&temp_archive, &metadata.sha256).await?;

    emit_install_phase(emitter, SERVICE_ID, InstallPhase::Extracting);

    let dest = bin_dir.clone();
    spawn_extract_cleanup(
        &temp_archive,
        || {},
        move |archive| {
            extract_composer(archive, &dest).map_err(|e| InfraError::Download(e.to_string()))
        },
    )
    .await?;

    // Rename extracted "composer" to "composer.phar"
    let extracted = bin_dir.join("composer");
    let phar_path = paths::composer_phar_path()?;

    if phar_path.exists() {
        tokio::fs::remove_file(&phar_path).await?;
    }
    tokio::fs::rename(&extracted, &phar_path).await?;

    // Update database
    composer_repo::set_composer_version(pool, &metadata.latest).await?;

    info!(
        "[Composer Download] Composer {} installed successfully",
        metadata.latest
    );
    Ok(())
}

/// Extracts the composer binary from a tar.gz archive.
fn extract_composer(archive_path: &Path, dest_dir: &Path) -> Result<()> {
    let file = File::open(archive_path)?;
    let decoder = GzDecoder::new(file);
    let mut archive = tar::Archive::new(decoder);

    for entry in archive.entries()? {
        let mut entry = entry?;
        let path = entry.path()?;

        let filename = path
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();

        // Only extract the "composer" file
        if filename == "composer" {
            let dest_path = dest_dir.join(&filename);
            entry.unpack(&dest_path)?;
            break;
        }
    }

    Ok(())
}
