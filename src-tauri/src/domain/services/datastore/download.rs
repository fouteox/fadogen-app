//! Download and extraction for datastore services.

use std::path::PathBuf;

use log::{debug, info};

use super::model::{ServiceType, ServiceVersionMeta, ServicesMetadata};
use crate::domain::services::core::installable::{ExtractFn, Installable};
use crate::domain::services::error::Result;
use crate::infra::{
    BINARIES_BASE_URL, binary_download_url, extract_archive, fetch_json, paths, temp_archive_path,
};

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

/// Wrapper that adapts a datastore service type + major version to [`Installable`].
pub struct DatastoreInstallable {
    pub service_type: ServiceType,
    pub major: String,
}

impl Installable for DatastoreInstallable {
    type Metadata = ServiceVersionMeta;

    fn service_id(&self) -> &str {
        // Leak-free: we build a temporary string, but service_id is only used
        // for event emission where it gets cloned anyway.
        // We return the static str for the service type; the full id with major
        // is handled by overriding the install phase emission in the caller.
        self.service_type.as_str()
    }

    fn display_name(&self) -> &str {
        self.service_type.display_name()
    }

    fn download_url(&self, _version: &str, metadata: &ServiceVersionMeta) -> Result<String> {
        Ok(binary_download_url(&metadata.filename))
    }

    fn temp_archive_path(&self, _version: &str, metadata: &ServiceVersionMeta) -> Result<PathBuf> {
        let binary_dir = paths::service_binary_dir(self.service_type.as_str(), &self.major)?;
        let parent = binary_dir.parent().unwrap_or(&binary_dir);
        let service_id = format!("{}-{}", self.service_type.as_str(), self.major);
        Ok(temp_archive_path(parent, &service_id, &metadata.filename))
    }

    fn sha256(&self, _version: &str, metadata: &ServiceVersionMeta) -> Option<String> {
        Some(metadata.sha256.clone())
    }

    fn download_timeout(&self) -> u64 {
        DOWNLOAD_TIMEOUT
    }

    fn make_extract_fn(&self, _version: &str) -> Result<ExtractFn> {
        let type_str = self.service_type.as_str().to_string();
        let major = self.major.clone();
        Ok(Box::new(move |archive| {
            let binary_dir = paths::service_binary_dir(&type_str, &major)
                .map_err(|e| crate::infra::error::InfraError::Download(e.to_string()))?;
            let parent = binary_dir.parent().unwrap_or(&binary_dir).to_path_buf();
            extract_archive(archive, &parent, &major, true).map(|_| ())
        }))
    }

    fn expected_binary_path(&self, _version: &str) -> Option<PathBuf> {
        paths::service_binary_dir(self.service_type.as_str(), &self.major)
            .ok()
            .map(|dir| dir.join(self.service_type.primary_executable()))
    }

    async fn post_install(&self, _version: &str, _metadata: &ServiceVersionMeta) -> Result<()> {
        Ok(())
    }
}

/// Downloads, verifies, extracts, and installs a datastore service binary
/// using the unified [`Installable`] pipeline.
pub async fn download_and_extract(
    emitter: &crate::shared::event_emitter::EventEmitter,
    service_type: ServiceType,
    major: &str,
    version_meta: &ServiceVersionMeta,
) -> Result<()> {
    info!(
        "[{} {}] Downloading version {}...",
        service_type.display_name(),
        major,
        version_meta.latest
    );

    let binary_dir = paths::service_binary_dir(service_type.as_str(), major)?;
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

    let parent = binary_dir.parent().unwrap_or(&binary_dir);
    tokio::fs::create_dir_all(parent).await?;

    let installable = DatastoreInstallable {
        service_type,
        major: major.to_string(),
    };
    crate::domain::services::core::installable::download_and_install(
        &installable,
        emitter,
        &version_meta.latest,
        version_meta,
    )
    .await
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
