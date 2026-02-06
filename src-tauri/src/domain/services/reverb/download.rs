//! Reverb download and installation.

use super::model::ReverbMetadataResponse;
use crate::domain::services::common::ServiceMetadata;
use crate::error::{AppError, Result};
use crate::infrastructure::{
    archive_extension_from_filename, create_download_client, download_with_progress,
    extract_archive, fetch_json, paths, BINARIES_BASE_URL,
};
use log::{debug, info};

fn metadata_url() -> String {
    format!("{}/metadata-reverb.json", BINARIES_BASE_URL)
}
const DOWNLOAD_TIMEOUT: u64 = 300; // 5 minutes

/// Fetches Reverb metadata from the server.
pub async fn fetch_metadata() -> Result<ServiceMetadata> {
    let url = metadata_url();
    debug!("[Reverb] Fetching metadata from {}", url);
    let response: ReverbMetadataResponse = fetch_json(&url, DOWNLOAD_TIMEOUT).await?;
    Ok(response.reverb)
}

/// Downloads and extracts Reverb to the installation directory.
pub async fn download_and_extract(
    app: &tauri::AppHandle,
    metadata: &ServiceMetadata,
) -> Result<()> {
    let install_dir = paths::reverb_binary_dir()?;
    info!("[Reverb] Installing to {}", install_dir.display());

    // Ensure parent directory exists
    if let Some(parent) = install_dir.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }

    // Build download URL
    let download_url = format!("{}/{}", BINARIES_BASE_URL, metadata.filename);
    info!("[Reverb] Downloading from {}", download_url);

    let actual_extension = archive_extension_from_filename(&metadata.filename);

    let temp_archive = install_dir
        .parent()
        .unwrap_or(&install_dir)
        .join(format!("reverb-downloading.{}", actual_extension));

    // Download with progress
    let client = create_download_client(DOWNLOAD_TIMEOUT)?;
    download_with_progress(
        app,
        &client,
        &download_url,
        &temp_archive,
        "reverb:download_progress",
        Some(&metadata.latest),
    )
    .await?;

    info!("[Reverb] Download complete, extracting...");

    // Extract archive using infrastructure helper
    let archive = temp_archive.clone();
    let dest = install_dir.parent().unwrap_or(&install_dir).to_path_buf();
    let dest_name = "reverb".to_string();
    tokio::task::spawn_blocking(move || extract_archive(&archive, &dest, &dest_name, false))
        .await
        .map_err(|e| AppError::Download(format!("Task join error: {}", e)))??;

    // Clean up temp file
    let _ = tokio::fs::remove_file(&temp_archive).await;

    // Verify extraction succeeded
    let artisan_path = install_dir.join("artisan");
    if !artisan_path.exists() {
        return Err(AppError::Download(format!(
            "Extraction failed: artisan not found at {}",
            artisan_path.display()
        )));
    }

    info!("[Reverb] Installation complete");
    Ok(())
}

/// Removes the Reverb installation.
pub async fn remove_installation() -> Result<()> {
    let install_dir = paths::reverb_binary_dir()?;
    if tokio::fs::try_exists(&install_dir).await.unwrap_or(false) {
        tokio::fs::remove_dir_all(&install_dir).await?;
    }

    let data_dir = paths::reverb_data_dir()?;
    if tokio::fs::try_exists(&data_dir).await.unwrap_or(false) {
        tokio::fs::remove_dir_all(&data_dir).await?;
    }

    Ok(())
}
