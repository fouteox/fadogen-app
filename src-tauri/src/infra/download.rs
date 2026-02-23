//! Download utilities with progress tracking.

use super::error::{InfraError, Result};
use crate::infra::http::reqwest::Client;
use crate::shared::event_emitter::EventEmitter;
use log::info;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::path::Path;
use std::time::Instant;
use tokio::io::AsyncWriteExt;

/// Base URL for Spin binary downloads (PHP, Composer).
pub const BINARIES_BASE_URL: &str = "https://binaries.fadogen.app";

/// Default timeout in seconds for downloading binaries.
pub const DOWNLOAD_TIMEOUT: u64 = 300;

/// Generic download progress for all services.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadProgress {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub bytes_downloaded: u64,
    pub total_bytes: u64,
    pub percentage: u8,
}

/// Downloads a file with progress events.
///
/// Emits progress events to the frontend with throttling (max every 100ms).
/// Creates parent directories if needed.
pub async fn download_with_progress(
    emitter: &EventEmitter,
    client: &Client,
    url: &str,
    dest: &Path,
    event_name: &str,
    version: Option<&str>,
) -> Result<u64> {
    let result = async {
        let mut response = client
            .get(url)
            .send()
            .await
            .map_err(|e| InfraError::Download(format!("Download failed: {}", e)))?;

        if !response.status().is_success() {
            return Err(InfraError::Download(format!(
                "HTTP {} for {}",
                response.status(),
                url
            )));
        }

        let total_bytes = response.content_length().unwrap_or(0);
        info!("[Download] File size: {} bytes", total_bytes);

        let mut bytes_downloaded = 0u64;

        if let Some(parent) = dest.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }

        let file = tokio::fs::File::create(dest).await?;
        let mut writer = tokio::io::BufWriter::new(file);

        let mut last_percentage = 0u8;
        let mut last_emit = Instant::now();

        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|e| InfraError::Download(format!("Download error: {}", e)))?
        {
            writer.write_all(&chunk).await?;
            bytes_downloaded += chunk.len() as u64;

            let percentage = if total_bytes > 0 {
                ((bytes_downloaded as f64 / total_bytes as f64) * 100.0) as u8
            } else {
                0
            };

            // Throttle progress events (max every 100ms)
            if percentage != last_percentage && last_emit.elapsed().as_millis() >= 100 {
                last_percentage = percentage;
                last_emit = Instant::now();

                emitter.emit_serialized(
                    event_name,
                    &DownloadProgress {
                        version: version.map(String::from),
                        bytes_downloaded,
                        total_bytes,
                        percentage,
                    },
                );
            }
        }

        // Emit final 100%
        emitter.emit_serialized(
            event_name,
            &DownloadProgress {
                version: version.map(String::from),
                bytes_downloaded: total_bytes,
                total_bytes,
                percentage: 100,
            },
        );

        writer.flush().await?;

        Ok(total_bytes)
    }
    .await;

    if result.is_err() {
        let _ = tokio::fs::remove_file(dest).await;
    }

    result
}

/// Downloads an archive, extracts it via a caller-provided function, and cleans up the temp file.
///
/// Encapsulates the common download -> extract -> cleanup pattern
/// used by PHP and Node.js downloads.
pub async fn download_extract_cleanup(
    emitter: &EventEmitter,
    url: &str,
    temp_archive: &Path,
    event_name: &str,
    version_label: Option<&str>,
    extract_fn: impl FnOnce(&Path) -> Result<()> + Send + 'static,
) -> Result<()> {
    let client = crate::infra::create_download_client(DOWNLOAD_TIMEOUT)?;
    download_with_progress(
        emitter,
        &client,
        url,
        temp_archive,
        event_name,
        version_label,
    )
    .await?;

    let archive = temp_archive.to_path_buf();
    tokio::task::spawn_blocking(move || extract_fn(&archive))
        .await
        .map_err(|e| InfraError::Download(format!("Task join error: {}", e)))??;

    let _ = tokio::fs::remove_file(temp_archive).await;

    Ok(())
}

/// Verifies that a file matches the expected SHA256 checksum.
pub async fn verify_sha256(path: &Path, expected: &str) -> Result<()> {
    let data = tokio::fs::read(path).await?;
    let hash = Sha256::digest(&data);
    let actual = format!("{:x}", hash);

    if actual != expected {
        return Err(InfraError::Download(format!(
            "SHA256 mismatch for {}: expected {}, got {}",
            path.display(),
            expected,
            actual
        )));
    }

    Ok(())
}
