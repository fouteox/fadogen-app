//! Reverb download and installation.

use super::model::ReverbMetadataResponse;
use crate::domain::services::ServiceId;

const SERVICE: ServiceId = ServiceId::Reverb;

/// Fetches Reverb metadata from the server.
/// Strips the `v` prefix from the version string (e.g. "v1.0.0" → "1.0.0")
/// so downstream code doesn't need to normalize.
pub async fn fetch_metadata(
) -> crate::error::Result<crate::domain::services::common::ServiceMetadata> {
    let url = format!(
        "{}/metadata-reverb.json",
        crate::infrastructure::BINARIES_BASE_URL
    );
    log::debug!("[Reverb] Fetching metadata from {}", url);
    let response: ReverbMetadataResponse = crate::infrastructure::fetch_json(&url, 300).await?;
    let mut metadata = response.reverb;
    if let Some(stripped) = metadata.latest.strip_prefix('v') {
        metadata.latest = stripped.to_string();
    }
    Ok(metadata)
}

crate::singleton_download!(custom {
    service: SERVICE,
    install_dir: crate::infrastructure::paths::reverb_binary_dir()?,
    verify_path: crate::infrastructure::paths::reverb_binary_dir()?.join("artisan"),
    verify_desc: "artisan",
    executable: false,
    remove_dirs: [
        crate::infrastructure::paths::reverb_binary_dir()?,
        crate::infrastructure::paths::reverb_data_dir()?,
    ],
});
