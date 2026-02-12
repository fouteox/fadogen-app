//! Reverb download and installation.

use super::model::ReverbMetadataResponse;
use crate::domain::services::common::{self, ServiceMetadata};
use crate::domain::services::ServiceId;
use crate::error::{AppError, Result};
use crate::infrastructure::{fetch_json, paths, BINARIES_BASE_URL};
use log::debug;

const SERVICE: ServiceId = ServiceId::Reverb;

fn metadata_url() -> String {
    format!("{}/metadata-reverb.json", BINARIES_BASE_URL)
}

/// Fetches Reverb metadata from the server.
/// Strips the `v` prefix from the version string (e.g. "v1.0.0" → "1.0.0")
/// so downstream code doesn't need to normalize.
pub async fn fetch_metadata() -> Result<ServiceMetadata> {
    let url = metadata_url();
    debug!("[Reverb] Fetching metadata from {}", url);
    let response: ReverbMetadataResponse = fetch_json(&url, 300).await?;
    let mut metadata = response.reverb;
    if let Some(stripped) = metadata.latest.strip_prefix('v') {
        metadata.latest = stripped.to_string();
    }
    Ok(metadata)
}

/// Downloads and extracts Reverb to the installation directory.
pub async fn download_and_extract(
    app: &tauri::AppHandle,
    metadata: &ServiceMetadata,
) -> Result<()> {
    let install_dir = paths::reverb_binary_dir()?;
    common::download_singleton_binary(app, metadata, SERVICE, &install_dir).await?;

    let artisan_path = install_dir.join("artisan");
    if !artisan_path.exists() {
        return Err(AppError::Download(format!(
            "Extraction failed: artisan not found at {}",
            artisan_path.display()
        )));
    }

    Ok(())
}

/// Removes the Reverb installation.
pub async fn remove_installation() -> Result<()> {
    common::remove_dirs(&[paths::reverb_binary_dir()?, paths::reverb_data_dir()?]).await
}
