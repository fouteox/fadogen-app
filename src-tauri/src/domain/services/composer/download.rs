//! Composer download and update module.

use super::model::ComposerMetadata;
use super::repository as composer_repo;
use crate::domain::services::error::Result;
use crate::infra::error::InfraError;
use crate::infra::{
    BINARIES_BASE_URL, archive_extension_from_filename, create_download_client,
    download_with_progress, fetch_json, paths, verify_sha256,
};
use crate::shared::constants::events;
use crate::shared::event_emitter::EventEmitter;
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
pub async fn download_composer_internal(emitter: &EventEmitter, pool: &SqlitePool) -> Result<()> {
    info!("[Composer Download] Starting...");

    let metadata = fetch_metadata().await?;
    let url = format!("{}/{}", BINARIES_BASE_URL, metadata.filename);

    info!(
        "[Composer Download] Downloading version {}...",
        metadata.latest
    );

    let bin_dir = paths::bin_dir()?;
    tokio::fs::create_dir_all(&bin_dir).await?;
    let actual_extension = archive_extension_from_filename(&metadata.filename);
    let temp_archive = bin_dir.join(format!("composer-downloading.{}", actual_extension));

    let client = create_download_client(DOWNLOAD_TIMEOUT)?;
    download_with_progress(
        emitter,
        &client,
        &url,
        &temp_archive,
        "composer-download-progress",
        None,
    )
    .await?;

    verify_sha256(&temp_archive, &metadata.sha256).await?;

    // Extract tar.gz (custom logic - single file)
    info!("[Composer Download] Extracting...");
    let archive = temp_archive.clone();
    let dest = bin_dir.clone();
    tokio::task::spawn_blocking(move || extract_composer(&archive, &dest))
        .await
        .map_err(|e| InfraError::Download(format!("Task join error: {}", e)))??;

    // Clean up temp archive
    let _ = tokio::fs::remove_file(&temp_archive).await;

    // Rename extracted "composer" to "composer.phar"
    let extracted = bin_dir.join("composer");
    let phar_path = paths::composer_phar_path()?;

    if phar_path.exists() {
        tokio::fs::remove_file(&phar_path).await?;
    }
    tokio::fs::rename(&extracted, &phar_path).await?;

    // Update database
    composer_repo::set_composer_version(pool, &metadata.latest).await?;

    emitter.emit_serialized(events::COMPOSER_DOWNLOAD_COMPLETE, &metadata.latest);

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
