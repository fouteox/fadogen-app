//! Download and extraction utilities for singleton service binaries.

use super::types::ServiceMetadata;
use crate::domain::services::core::ServiceId;
use crate::domain::services::error::Result;
use crate::infra::error::InfraError;
use crate::infra::{
    BINARIES_BASE_URL, DOWNLOAD_TIMEOUT, archive_extension_from_filename, create_download_client,
    download_with_progress, extract_archive, verify_sha256,
};
use crate::shared::event_emitter::EventEmitter;
use log::info;
use std::path::{Path, PathBuf};

/// Downloads and extracts a singleton service binary archive.
pub async fn download_singleton_binary(
    emitter: &EventEmitter,
    metadata: &ServiceMetadata,
    service: ServiceId,
    install_dir: &Path,
) -> Result<()> {
    let parent_dir = install_dir.parent().ok_or_else(|| {
        InfraError::Path(format!(
            "{}: install path has no parent",
            service.display_name()
        ))
    })?;

    info!(
        "[{}] Installing to {}",
        service.display_name(),
        install_dir.display()
    );
    tokio::fs::create_dir_all(parent_dir).await?;

    let download_url = format!("{}/{}", BINARIES_BASE_URL, metadata.filename);
    info!(
        "[{}] Downloading from {}",
        service.display_name(),
        download_url
    );

    let extension = archive_extension_from_filename(&metadata.filename);
    let temp_archive = parent_dir.join(format!("{}-downloading.{}", service.as_str(), extension));
    let download_event = format!("{}:download_progress", service.as_str());

    let client = create_download_client(DOWNLOAD_TIMEOUT)?;
    download_with_progress(
        emitter,
        &client,
        &download_url,
        &temp_archive,
        &download_event,
        Some(&metadata.latest),
    )
    .await?;

    verify_sha256(&temp_archive, &metadata.sha256).await?;

    info!(
        "[{}] Download complete, extracting...",
        service.display_name()
    );

    let archive = temp_archive.clone();
    let dest = parent_dir.to_path_buf();
    let dir_name = service.as_str().to_string();
    tokio::task::spawn_blocking(move || extract_archive(&archive, &dest, &dir_name, false))
        .await
        .map_err(|e| InfraError::Download(format!("Task join error: {}", e)))??;

    let _ = tokio::fs::remove_file(&temp_archive).await;

    info!("[{}] Installation complete", service.display_name());
    Ok(())
}

/// Removes multiple directories if they exist.
pub async fn remove_dirs(dirs: &[PathBuf]) -> Result<()> {
    for dir in dirs {
        if tokio::fs::try_exists(dir).await.unwrap_or(false) {
            tokio::fs::remove_dir_all(dir).await?;
        }
    }
    Ok(())
}
