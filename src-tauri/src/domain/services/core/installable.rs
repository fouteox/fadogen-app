//! Unified download→extract→verify→post-install pipeline for ALL service types.
//!
//! The [`Installable`] trait provides a single abstraction for the download/install
//! mechanics shared across versioned runtimes, companion tools, singletons, and datastores.
//! The [`download_and_install`] function orchestrates the full pipeline with event emission.

use std::path::{Path, PathBuf};

use log::info;

use crate::domain::services::error::Result;
use crate::infra::error::InfraError;
use crate::infra::{EmittingInstallParams, install_with_events, verify_binary_created};
use crate::shared::constants::events;
use crate::shared::event_emitter::EventEmitter;
use crate::shared::events as typed_events;
use crate::shared::events::{InstallPhase, emit_install_phase};

/// Boxed extraction closure compatible with [`install_with_events`].
pub type ExtractFn = Box<dyn FnOnce(&Path) -> std::result::Result<(), InfraError> + Send>;

/// Specification for downloading and installing a service binary.
///
/// Implemented by all service types: versioned runtimes (PHP, Node),
/// companion tools (Composer, Bun), singletons (Reverb, Garage, Typesense),
/// and datastores (MariaDB, MySQL, PostgreSQL, Redis, Valkey).
pub trait Installable: Send + Sync {
    /// Metadata type needed for download (e.g., version info, SHA256, filename).
    type Metadata: Clone + Send + Sync;

    /// Short identifier for events and logging (e.g., "php", "reverb", "mariadb-10").
    fn service_id(&self) -> &str;

    /// Human-readable name for logging (e.g., "PHP", "Reverb", "MariaDB").
    fn display_name(&self) -> &str;

    /// Download URL for the given version.
    fn download_url(&self, version: &str, metadata: &Self::Metadata) -> Result<String>;

    /// Temporary archive path during download.
    fn temp_archive_path(&self, version: &str, metadata: &Self::Metadata) -> Result<PathBuf>;

    /// Optional SHA256 checksum for verification.
    fn sha256(&self, _version: &str, _metadata: &Self::Metadata) -> Option<String> {
        None
    }

    /// Download timeout in seconds.
    fn download_timeout(&self) -> u64 {
        crate::infra::DOWNLOAD_TIMEOUT
    }

    /// Produces an extraction closure that runs in `spawn_blocking`.
    fn make_extract_fn(&self, version: &str) -> Result<ExtractFn>;

    /// Path to verify after extraction. `None` skips verification.
    fn expected_binary_path(&self, version: &str) -> Option<PathBuf> {
        let _ = version;
        None
    }

    /// Post-install hook (DB registration, config generation, etc.).
    async fn post_install(&self, version: &str, metadata: &Self::Metadata) -> Result<()>;
}

/// Unified download→verify→extract→verify binary→post-install pipeline.
///
/// Emits `Downloading` and `Extracting` phases automatically, plus
/// `SERVICE_INSTALL_COMPLETE` on success.
/// The caller is responsible for emitting `Requested` before calling this.
pub async fn download_and_install<I: Installable>(
    installable: &I,
    emitter: &EventEmitter,
    version: &str,
    metadata: &I::Metadata,
) -> Result<()> {
    let sid = installable.service_id();
    let display = installable.display_name();

    emit_install_phase(emitter, sid, InstallPhase::Downloading);

    let url = installable.download_url(version, metadata)?;
    info!("[{display}] Downloading from: {url}");

    let temp = installable.temp_archive_path(version, metadata)?;
    if let Some(parent) = temp.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }

    let sha = installable.sha256(version, metadata);
    let extract = installable.make_extract_fn(version)?;

    let emitter_clone = emitter.clone();
    let sid_owned = sid.to_string();
    install_with_events(
        &EmittingInstallParams {
            emitter,
            service_id: sid,
            url: &url,
            temp_archive: &temp,
            version_label: Some(version),
            sha256: sha.as_deref(),
            timeout: installable.download_timeout(),
        },
        move || emit_install_phase(&emitter_clone, &sid_owned, InstallPhase::Extracting),
        extract,
    )
    .await?;

    if let Some(binary) = installable.expected_binary_path(version) {
        verify_binary_created(&binary, display).await?;
    }

    installable.post_install(version, metadata).await?;

    emitter.emit_serialized(
        events::SERVICE_INSTALL_COMPLETE,
        &typed_events::ServiceInstallComplete {
            service_id: sid.to_string(),
        },
    );

    info!("[{display}] {version} installed successfully");
    Ok(())
}
