//! Composer download and update module.

use super::model::{ComposerDownloadProgress, ComposerMetadata};
use crate::error::{AppError, Result};
use crate::infrastructure::{db, paths};
use flate2::read::GzDecoder;
use log::{debug, info};
use reqwest::Client;
use sqlx::SqlitePool;
use std::fs::File;
use std::time::Duration;
use tauri::{AppHandle, Emitter};
use tokio::io::AsyncWriteExt;

const BINARIES_BASE_URL: &str = "https://binaries.fadogen.app";

/// Creates an HTTP client with configured timeouts.
fn create_http_client() -> Result<Client> {
    Client::builder()
        .timeout(Duration::from_secs(120))
        .connect_timeout(Duration::from_secs(30))
        .user_agent("Fadogen/1.0")
        .build()
        .map_err(|e| AppError::Download(format!("Failed to create HTTP client: {}", e)))
}

/// Fetches Composer metadata from server.
pub async fn fetch_metadata() -> Result<ComposerMetadata> {
    let url = format!("{}/metadata-composer.json", BINARIES_BASE_URL);
    debug!("[Composer Download] Fetching metadata from: {}", url);

    let client = create_http_client()?;
    let response = client
        .get(&url)
        .send()
        .await
        .map_err(|e| AppError::Download(format!("Failed to fetch metadata: {}", e)))?;

    if !response.status().is_success() {
        return Err(AppError::Download(format!(
            "HTTP {} fetching metadata",
            response.status()
        )));
    }

    response
        .json()
        .await
        .map_err(|e| AppError::Download(format!("Failed to parse metadata: {}", e)))
}

/// Downloads and installs/updates Composer.
pub async fn download_composer_internal(app: &AppHandle, pool: &SqlitePool) -> Result<()> {
    info!("[Composer Download] Starting...");

    let metadata = fetch_metadata().await?;
    let url = format!("{}/{}", BINARIES_BASE_URL, metadata.filename);

    info!(
        "[Composer Download] Downloading version {}...",
        metadata.latest
    );

    let client = create_http_client()?;
    let mut response = client
        .get(&url)
        .send()
        .await
        .map_err(|e| AppError::Download(format!("Download failed: {}", e)))?;

    if !response.status().is_success() {
        return Err(AppError::Download(format!(
            "HTTP {} for {}",
            response.status(),
            url
        )));
    }

    let total_bytes = response.content_length().unwrap_or(0);
    let mut bytes_downloaded: u64 = 0;

    // Download to temp file
    let binaries_dir = paths::binaries_dir()?;
    tokio::fs::create_dir_all(&binaries_dir).await?;
    let temp_archive = binaries_dir.join("composer-downloading.tar.gz");

    let file = tokio::fs::File::create(&temp_archive).await?;
    let mut writer = tokio::io::BufWriter::new(file);

    let mut last_percentage: u8 = 0;
    let mut last_emit = std::time::Instant::now();

    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| AppError::Download(format!("Download error: {}", e)))?
    {
        writer.write_all(&chunk).await?;
        bytes_downloaded += chunk.len() as u64;

        let percentage = if total_bytes > 0 {
            ((bytes_downloaded as f64 / total_bytes as f64) * 100.0) as u8
        } else {
            0
        };

        // Emit progress event only if percentage changed and at least 100ms elapsed
        if percentage != last_percentage && last_emit.elapsed().as_millis() >= 100 {
            last_percentage = percentage;
            last_emit = std::time::Instant::now();

            let _ = app.emit(
                "composer-download-progress",
                ComposerDownloadProgress {
                    bytes_downloaded,
                    total_bytes,
                    percentage,
                },
            );
        }
    }

    // Always emit final 100% progress
    let _ = app.emit(
        "composer-download-progress",
        ComposerDownloadProgress {
            bytes_downloaded: total_bytes,
            total_bytes,
            percentage: 100,
        },
    );

    writer.flush().await?;
    drop(writer);

    // Extract tar.gz
    info!("[Composer Download] Extracting...");
    let archive = temp_archive.clone();
    let dest = binaries_dir.clone();
    tokio::task::spawn_blocking(move || extract_tar_gz(&archive, &dest))
        .await
        .map_err(|e| AppError::Download(format!("Task join error: {}", e)))??;

    // Clean up temp archive
    let _ = tokio::fs::remove_file(&temp_archive).await;

    // Rename extracted "composer" to "composer.phar"
    let extracted = binaries_dir.join("composer");
    let phar_path = paths::composer_phar_path()?;

    // Remove old phar if exists
    if phar_path.exists() {
        tokio::fs::remove_file(&phar_path).await?;
    }
    tokio::fs::rename(&extracted, &phar_path).await?;

    // Update database
    db::set_composer_version(pool, &metadata.latest).await?;

    let _ = app.emit("composer-download-complete", &metadata.latest);

    info!(
        "[Composer Download] Composer {} installed successfully",
        metadata.latest
    );
    Ok(())
}

/// Extracts a tar.gz archive to a destination directory.
fn extract_tar_gz(archive_path: &std::path::Path, dest_dir: &std::path::Path) -> Result<()> {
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
