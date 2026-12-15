//! Download utilities with progress tracking.

use super::error::{InfraError, Result};
use crate::infra::archive::archive_extension_from_filename;
use crate::infra::http::reqwest::Client;
use crate::shared::constants::events;
use crate::shared::event_emitter::EventEmitter;
use crate::shared::events::ServiceDownloadProgress;
use log::info;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::time::Instant;
use tokio::io::AsyncWriteExt;

/// Base URL for Fadogen binary downloads (PHP, Composer).
pub const BINARIES_BASE_URL: &str = "https://binaries.fadogen.app";

/// Default timeout in seconds for downloading binaries.
pub const DOWNLOAD_TIMEOUT: u64 = 300;

/// Generic download progress for all services.
#[derive(Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DownloadProgress {
    pub version: Option<String>,
    pub bytes_downloaded: u64,
    pub total_bytes: u64,
    pub percentage: u8,
}

/// Downloads a file with progress events.
///
/// Calls `progress_fn` with throttling (max every 100ms).
/// Creates parent directories if needed.
async fn download_with_progress(
    progress_fn: &impl Fn(&DownloadProgress),
    client: &Client,
    url: &str,
    dest: &Path,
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

                progress_fn(&DownloadProgress {
                    version: version.map(String::from),
                    bytes_downloaded,
                    total_bytes,
                    percentage,
                });
            }
        }

        // Emit final 100%
        progress_fn(&DownloadProgress {
            version: version.map(String::from),
            bytes_downloaded: total_bytes,
            total_bytes,
            percentage: 100,
        });

        writer.flush().await?;

        Ok(total_bytes)
    }
    .await;

    if result.is_err() {
        let _ = tokio::fs::remove_file(dest).await;
    }

    result
}

/// Extracts an archive in a blocking task and removes the temp file.
///
/// `on_extract_start` is called before spawning the blocking task,
/// allowing callers to emit the Extracting phase at the right moment.
pub(crate) async fn spawn_extract_cleanup(
    temp_archive: &Path,
    on_extract_start: impl FnOnce(),
    extract_fn: impl FnOnce(&Path) -> Result<()> + Send + 'static,
) -> Result<()> {
    on_extract_start();
    let archive = temp_archive.to_path_buf();
    tokio::task::spawn_blocking(move || extract_fn(&archive))
        .await
        .map_err(|e| InfraError::Download(format!("Task join error: {}", e)))??;
    let _ = tokio::fs::remove_file(temp_archive).await;
    Ok(())
}

/// Configuration for the [`install_binary`] pipeline.
struct InstallBinaryParams<'a> {
    url: &'a str,
    temp_archive: &'a Path,
    version_label: Option<&'a str>,
    sha256: Option<&'a str>,
    timeout: u64,
}

/// Downloads, optionally verifies SHA256, extracts, and cleans up a binary archive.
///
/// Unified pipeline for all binary installations (runtimes, singletons, datastores, companions).
async fn install_binary(
    progress_fn: &impl Fn(&DownloadProgress),
    params: &InstallBinaryParams<'_>,
    on_extract_start: impl FnOnce(),
    extract_fn: impl FnOnce(&Path) -> Result<()> + Send + 'static,
) -> Result<u64> {
    let client = crate::infra::create_download_client(params.timeout)?;
    let size = download_with_progress(
        progress_fn,
        &client,
        params.url,
        params.temp_archive,
        params.version_label,
    )
    .await?;
    if let Some(expected) = params.sha256 {
        verify_sha256(params.temp_archive, expected).await?;
    }
    spawn_extract_cleanup(params.temp_archive, on_extract_start, extract_fn).await?;
    Ok(size)
}

pub(crate) async fn download_verified(url: &str, dest: &Path, digest: &str) -> Result<()> {
    let client = super::create_download_client(DOWNLOAD_TIMEOUT)?;
    download_with_progress(&|_| {}, &client, url, dest, None).await?;
    verify_sha256(dest, digest).await
}

/// Verifies that a file matches the expected SHA256 checksum.
async fn verify_sha256(path: &Path, expected: &str) -> Result<()> {
    let actual = sha256_file(path).await?;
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

/// The hex SHA-256 of a file.
///
/// Streams the file in chunks on a blocking thread so a multi-hundred-MB archive
/// is neither fully buffered in RAM nor hashed (CPU-bound) on a tokio worker.
pub async fn sha256_file(path: &Path) -> Result<String> {
    let path = path.to_path_buf();
    tokio::task::spawn_blocking(move || -> Result<String> {
        let mut file = std::fs::File::open(&path)?;
        let mut hasher = Sha256::new();
        let mut buf = [0u8; 64 * 1024];
        loop {
            let n = std::io::Read::read(&mut file, &mut buf)?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
        Ok(hex::encode(hasher.finalize()))
    })
    .await
    .map_err(|e| InfraError::Download(format!("SHA256 hashing task failed: {e}")))?
}

/// Builds a download URL from the binaries server.
pub fn binary_download_url(filename: &str) -> String {
    format!("{}/{}", BINARIES_BASE_URL, filename)
}

/// Verifies that an expected binary exists after extraction, logging directory
/// contents on failure for debugging.
pub async fn verify_binary_created(binary_path: &Path, display_name: &str) -> Result<()> {
    if !binary_path.exists() {
        if let Some(parent) = binary_path.parent()
            && let Ok(entries) = std::fs::read_dir(parent)
        {
            let files: Vec<_> = entries
                .filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().to_string())
                .collect();
            log::error!(
                "[{display_name} Download] Files in binaries dir: {:?}",
                files
            );
        }
        return Err(InfraError::Download(format!(
            "Extraction failed: {} binary not created at {}",
            display_name,
            binary_path.display()
        )));
    }
    Ok(())
}

/// Builds a temp archive path: `parent/{service_id}-downloading.{ext}`.
pub fn temp_archive_path(parent: &Path, service_id: &str, filename: &str) -> PathBuf {
    let ext = archive_extension_from_filename(filename);
    parent.join(format!("{}-downloading.{}", service_id, ext))
}

/// Configuration for the [`install_with_events`] pipeline.
pub struct EmittingInstallParams<'a> {
    pub emitter: &'a EventEmitter,
    pub service_id: &'a str,
    pub url: &'a str,
    pub temp_archive: &'a Path,
    pub version_label: Option<&'a str>,
    pub sha256: Option<&'a str>,
    pub timeout: u64,
}

/// The progress callback that emits `SERVICE_DOWNLOAD_PROGRESS` for `service_id`.
fn progress_events(emitter: &EventEmitter, service_id: &str) -> impl Fn(&DownloadProgress) + use<> {
    let emitter = emitter.clone();
    let service_id = service_id.to_string();
    move |progress: &DownloadProgress| {
        emitter.emit_serialized(
            events::SERVICE_DOWNLOAD_PROGRESS,
            &ServiceDownloadProgress {
                service_id: service_id.clone(),
                progress: progress.clone(),
            },
        );
    }
}

/// Downloads `url` into `dest` with event-based progress, and nothing else:
/// the caller verifies and extracts. A failed download leaves no `dest`.
pub async fn download_with_events(
    emitter: &EventEmitter,
    service_id: &str,
    url: &str,
    dest: &Path,
    version_label: Option<&str>,
    timeout: u64,
) -> Result<u64> {
    let client = crate::infra::create_download_client(timeout)?;
    download_with_progress(
        &progress_events(emitter, service_id),
        &client,
        url,
        dest,
        version_label,
    )
    .await
}

/// Full download→verify→extract→cleanup pipeline with event-based progress.
///
/// Emits `SERVICE_DOWNLOAD_PROGRESS` events automatically during download.
/// The caller provides `on_extract_start` and `extract_fn` for extraction.
pub async fn install_with_events(
    params: &EmittingInstallParams<'_>,
    on_extract_start: impl FnOnce(),
    extract_fn: impl FnOnce(&Path) -> Result<()> + Send + 'static,
) -> Result<u64> {
    install_binary(
        &progress_events(params.emitter, params.service_id),
        &InstallBinaryParams {
            url: params.url,
            temp_archive: params.temp_archive,
            version_label: params.version_label,
            sha256: params.sha256,
            timeout: params.timeout,
        },
        on_extract_start,
        extract_fn,
    )
    .await
}
