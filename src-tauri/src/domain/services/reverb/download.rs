//! Reverb download and installation.

use super::model::ReverbMetadataResponse;

/// Fetches Reverb metadata from the server.
/// Strips the `v` prefix from the version string (e.g. "v1.0.0" → "1.0.0")
/// so downstream code doesn't need to normalize.
pub async fn fetch_metadata()
-> crate::domain::services::error::Result<crate::domain::services::singleton::ServiceMetadata> {
    let url = format!("{}/metadata-reverb.json", crate::infra::BINARIES_BASE_URL);
    log::debug!("[Reverb] Fetching metadata from {}", url);
    let response: ReverbMetadataResponse = crate::infra::fetch_json(&url, 300).await?;
    let mut metadata = response.reverb;
    if let Some(stripped) = metadata.latest.strip_prefix('v') {
        metadata.latest = stripped.to_string();
    }
    Ok(metadata)
}

crate::singleton_download!(custom {
    remove_dirs: [
        crate::infra::paths::reverb_binary_dir()?,
        crate::infra::paths::reverb_data_dir()?,
    ],
});
