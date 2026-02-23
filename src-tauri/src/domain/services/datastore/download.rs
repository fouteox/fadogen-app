//! Download and extraction for datastore services.

use super::model::{ServiceType, ServiceVersionMeta, ServicesMetadata};
use crate::domain::services::error::Result;
use crate::infra::error::InfraError;
use crate::infra::{
    BINARIES_BASE_URL, archive_extension_from_filename, create_download_client,
    download_with_progress, fetch_json, paths, verify_sha256,
};
use crate::shared::event_emitter::EventEmitter;
use log::{debug, info};

const DOWNLOAD_TIMEOUT: u64 = 600; // 10 minutes for large database binaries

/// Returns the services metadata URL for the current platform and architecture.
fn metadata_url() -> String {
    format!(
        "{}/metadata-services-{}-{}.json",
        BINARIES_BASE_URL,
        paths::platform_name(),
        paths::arch_name()
    )
}

/// Fetches services metadata from the server.
pub async fn fetch_metadata() -> Result<ServicesMetadata> {
    let url = metadata_url();
    debug!("[Services] Fetching metadata from: {}", url);
    Ok(fetch_json(&url, DOWNLOAD_TIMEOUT).await?)
}

/// Downloads and installs a service version.
pub async fn download_service(
    emitter: &EventEmitter,
    service_type: ServiceType,
    major: &str,
    version_meta: &ServiceVersionMeta,
) -> Result<()> {
    let type_str = service_type.as_str();
    info!(
        "[{} {}] Starting download of version {}...",
        service_type.display_name(),
        major,
        version_meta.latest
    );

    let binary_dir = paths::service_binary_dir(type_str, major)?;
    let primary_exe = binary_dir.join(service_type.primary_executable());

    // Clean existing directory if corrupted
    if binary_dir.exists() && !primary_exe.exists() {
        info!(
            "[{} {}] Removing corrupted installation",
            service_type.display_name(),
            major
        );
        tokio::fs::remove_dir_all(&binary_dir).await?;
    }

    // Download archive
    let url = format!("{}/{}", BINARIES_BASE_URL, version_meta.filename);
    info!(
        "[{} {}] Downloading from: {}",
        service_type.display_name(),
        major,
        url
    );

    let actual_extension = archive_extension_from_filename(&version_meta.filename);
    let temp_archive = binary_dir.parent().unwrap_or(&binary_dir).join(format!(
        "{}-{}-downloading.{}",
        type_str, major, actual_extension
    ));

    tokio::fs::create_dir_all(binary_dir.parent().unwrap_or(&binary_dir)).await?;

    let client = create_download_client(DOWNLOAD_TIMEOUT)?;
    let event_name = format!("service-download-progress:{}-{}", type_str, major);
    download_with_progress(
        emitter,
        &client,
        &url,
        &temp_archive,
        &event_name,
        Some(&version_meta.latest),
    )
    .await?;

    verify_sha256(&temp_archive, &version_meta.sha256).await?;

    info!(
        "[{} {}] Download complete, extracting...",
        service_type.display_name(),
        major
    );

    // Extract archive using infrastructure helper (strips first component automatically)
    let archive = temp_archive.clone();
    let dest = binary_dir.parent().unwrap_or(&binary_dir).to_path_buf();
    let dest_name = major.to_string();
    tokio::task::spawn_blocking(move || {
        crate::infra::extract_archive(&archive, &dest, &dest_name, true)
    })
    .await
    .map_err(|e| InfraError::Download(format!("Task join error: {}", e)))??;

    // Clean up temp file
    let _ = tokio::fs::remove_file(&temp_archive).await;

    // Verify extraction succeeded
    if !primary_exe.exists() {
        return Err(InfraError::Download(format!(
            "Extraction failed: {} binary not created at {}",
            service_type.display_name(),
            primary_exe.display()
        ))
        .into());
    }

    info!(
        "[{} {}] Installed successfully",
        service_type.display_name(),
        major
    );

    Ok(())
}

/// Removes service binaries.
pub async fn remove_service_binaries(service_type: ServiceType, major: &str) -> Result<()> {
    let binary_dir = paths::service_binary_dir(service_type.as_str(), major)?;

    if tokio::fs::try_exists(&binary_dir).await.unwrap_or(false) {
        info!(
            "[{} {}] Removing binaries...",
            service_type.display_name(),
            major
        );
        tokio::fs::remove_dir_all(&binary_dir).await?;
    }

    Ok(())
}

/// Removes service data directory.
pub async fn remove_service_data(service_type: ServiceType, major: &str) -> Result<()> {
    let data_dir = paths::service_data_dir(service_type.as_str(), major)?;

    if tokio::fs::try_exists(&data_dir).await.unwrap_or(false) {
        info!(
            "[{} {}] Removing data directory...",
            service_type.display_name(),
            major
        );
        tokio::fs::remove_dir_all(&data_dir).await?;
    }

    // Also remove log directory
    let log_dir = paths::service_log_dir(service_type.as_str(), major)?;
    if tokio::fs::try_exists(&log_dir).await.unwrap_or(false) {
        tokio::fs::remove_dir_all(&log_dir).await?;
    }

    Ok(())
}
