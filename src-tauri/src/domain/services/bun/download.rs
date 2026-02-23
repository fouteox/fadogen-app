//! Bun download and update module.

use super::model::{BunMetadata, GitHubRelease};
use super::repository as bun_repo;
use crate::domain::services::error::Result;
use crate::infra::error::InfraError;
use crate::infra::{create_download_client, download_with_progress, paths, set_executable};
use crate::shared::constants::events;
use crate::shared::event_emitter::EventEmitter;
use log::{debug, info};
use sqlx::SqlitePool;
use std::fs::File;
use std::path::Path;

const GITHUB_API_URL: &str = "https://api.github.com/repos/oven-sh/bun/releases/latest";
const DOWNLOAD_TIMEOUT: u64 = 120;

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

/// Downloads and installs/updates Bun.
pub async fn download_bun_internal(emitter: &EventEmitter, pool: &SqlitePool) -> Result<()> {
    info!("[Bun Download] Starting...");

    let metadata = fetch_metadata().await?;
    let archive = archive_name();
    let url = format!(
        "https://github.com/oven-sh/bun/releases/latest/download/{}",
        archive
    );

    info!("[Bun Download] Downloading version {}...", metadata.latest);

    let bin_dir = paths::bin_dir()?;
    tokio::fs::create_dir_all(&bin_dir).await?;
    let temp_archive = bin_dir.join("bun-downloading.zip");

    let client = create_download_client(DOWNLOAD_TIMEOUT)?;
    download_with_progress(
        emitter,
        &client,
        &url,
        &temp_archive,
        "bun-download-progress",
        None,
    )
    .await?;

    info!("[Bun Download] Extracting...");

    let archive_path = temp_archive.clone();
    let dest = bin_dir.clone();
    tokio::task::spawn_blocking(move || extract_bun(&archive_path, &dest))
        .await
        .map_err(|e| InfraError::Download(format!("Task join error: {}", e)))??;

    // Clean up temp archive
    let _ = tokio::fs::remove_file(&temp_archive).await;

    // Update database
    bun_repo::set_bun_version(pool, &metadata.latest).await?;

    emitter.emit_serialized(events::BUN_DOWNLOAD_COMPLETE, &metadata.latest);

    info!(
        "[Bun Download] Bun {} installed successfully",
        metadata.latest
    );
    Ok(())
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

/// Extracts the Bun binary from a zip archive.
fn extract_bun(archive_path: &Path, dest_dir: &Path) -> Result<()> {
    let file = File::open(archive_path)?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|e| InfraError::Download(format!("Failed to open zip: {}", e)))?;

    let binary_name = if cfg!(windows) { "bun.exe" } else { "bun" };

    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| InfraError::Download(format!("Failed to read zip entry: {}", e)))?;

        let name = entry.name().to_string();

        // Look for "bun-*/bun" or "bun-*/bun.exe"
        if name.ends_with(&format!("/{}", binary_name)) || name == binary_name {
            let dest_path = dest_dir.join(binary_name);

            // Remove existing binary
            if dest_path.exists() {
                std::fs::remove_file(&dest_path)?;
            }

            let mut outfile = File::create(&dest_path)?;
            std::io::copy(&mut entry, &mut outfile)?;

            set_executable(&dest_path)?;

            info!("[Bun Download] Extracted to: {}", dest_path.display());
            return Ok(());
        }
    }

    Err(InfraError::Download("Bun binary not found in archive".to_string()).into())
}
