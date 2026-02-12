//! Typesense download and installation.

use crate::domain::services::common::{self, ServiceMetadata};
use crate::domain::services::ServiceId;
use crate::error::{AppError, Result};
use crate::infrastructure::{fetch_json, paths, set_executable, BINARIES_BASE_URL};
use log::debug;

const SERVICE: ServiceId = ServiceId::Typesense;

fn metadata_url() -> String {
    let platform = paths::platform_name();
    let arch = paths::arch_name();
    format!(
        "{}/metadata-typesense-{}-{}.json",
        BINARIES_BASE_URL, platform, arch
    )
}

/// Fetches Typesense metadata from the server.
pub async fn fetch_metadata() -> Result<ServiceMetadata> {
    let url = metadata_url();
    debug!("[Typesense] Fetching metadata from {}", url);
    fetch_json(&url, 300).await
}

/// Downloads and extracts Typesense to the installation directory.
pub async fn download_and_extract(
    app: &tauri::AppHandle,
    metadata: &ServiceMetadata,
) -> Result<()> {
    common::download_singleton_binary(app, metadata, SERVICE, &paths::typesense_binary_dir()?)
        .await?;

    let binary_path = paths::typesense_binary_path()?;
    if !binary_path.exists() {
        return Err(AppError::Download(format!(
            "Extraction failed: typesense-server binary not found at {}",
            binary_path.display()
        )));
    }

    set_executable(&binary_path)?;

    Ok(())
}

/// Removes the Typesense installation.
pub async fn remove_installation() -> Result<()> {
    common::remove_dirs(&[paths::typesense_binary_dir()?, paths::typesense_data_dir()?]).await
}
