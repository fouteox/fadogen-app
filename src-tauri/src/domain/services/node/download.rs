//! Node.js download and extraction module.
//!
//! Handles:
//! - Extraction of bundled Node.js archive at first launch
//! - Download of additional Node.js versions
//! - Removal of Node.js versions

use std::collections::HashMap;
use std::path::Path;

use log::{debug, info};
use sqlx::SqlitePool;

use super::model::{DISPLAY_NAME, EndOfLifeAPIResponse, NodeMetadata, SERVICE_ID};
use super::repository as node_repo;
use crate::domain::services::error::{Result, ServiceError};
use crate::infra::download::DownloadProgress;
use crate::infra::error::InfraError;
use crate::infra::{
    DOWNLOAD_TIMEOUT, command::silent_cmd, download_extract_cleanup, fetch_json, paths,
    set_executable,
};
use crate::shared::event_emitter::EventEmitter;
use crate::shared::events::{InstallPhase, emit_install_phase};

const NODEJS_DIST_URL: &str = "https://nodejs.org/dist";
const ENDOFLIFE_API_URL: &str = "https://endoflife.date/api/v1/products/nodejs";

/// Returns the Node.js archive name for the current platform.
fn archive_name(version: &str) -> String {
    let platform = if cfg!(target_os = "macos") {
        "darwin"
    } else if cfg!(target_os = "windows") {
        "win"
    } else {
        "linux"
    };

    let arch = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x64"
    };

    let ext = if cfg!(windows) { "zip" } else { "tar.gz" };

    format!("node-v{}-{}-{}.{}", version, platform, arch, ext)
}

/// Extracts the bundled Node.js archive at first launch.
pub async fn ensure_bundled_node_extracted(pool: &SqlitePool, bundled_version: &str) -> Result<()> {
    let check_binary = paths::node_binary_path(bundled_version)?;

    if !check_binary.exists() {
        info!(
            "[Node Extract] Extracting bundled Node.js {}...",
            bundled_version
        );

        let archive_name = format!("node-{}.{}", bundled_version, paths::archive_extension());
        let archive_path = paths::resolve_resource(&format!("resources/{}", archive_name))?;

        let archive = archive_path.clone();
        let dest = paths::bin_dir()?;
        let dest_name = paths::node_version_name(bundled_version);
        tokio::task::spawn_blocking(move || extract_archive(&archive, &dest, &dest_name))
            .await
            .map_err(|e| InfraError::Download(format!("Task join error: {}", e)))??;

        info!(
            "[Node Extract] Node.js {} extracted successfully",
            bundled_version
        );
    } else {
        debug!(
            "[Node Extract] Node.js {} already extracted at {}",
            bundled_version,
            check_binary.display()
        );
    }

    let minor = get_installed_patch_version(bundled_version)
        .await
        .unwrap_or_else(|| format!("{}.0.0", bundled_version));

    if !node_repo::is_node_version_installed(pool, bundled_version).await? {
        let is_first = node_repo::get_installed_node_versions(pool)
            .await?
            .is_empty();
        node_repo::register_node_version(pool, bundled_version, &minor, is_first).await?;
        if is_first {
            node_repo::set_default_node_version(pool, bundled_version).await?;
            crate::domain::services::core::markers::set_node_default(bundled_version)?;
        }
    }

    Ok(())
}

/// Extracts an archive (tar.gz or zip) to a destination directory.
fn extract_archive(archive_path: &Path, dest_dir: &Path, major: &str) -> Result<()> {
    std::fs::create_dir_all(dest_dir)?;

    let version_dir = crate::infra::extract_archive(archive_path, dest_dir, major, true)?;

    let bin_dir = version_dir.join("bin");
    if bin_dir.exists() {
        for entry in std::fs::read_dir(&bin_dir)?.flatten() {
            let path = entry.path();
            if path.is_file() {
                set_executable(&path)?;
            }
        }
    }

    Ok(())
}

/// Fetches available Node.js versions from endoflife.date API.
pub async fn fetch_metadata() -> Result<HashMap<String, NodeMetadata>> {
    debug!(
        "[Node Download] Fetching metadata from: {}",
        ENDOFLIFE_API_URL
    );

    let api_response: EndOfLifeAPIResponse =
        fetch_json(ENDOFLIFE_API_URL, DOWNLOAD_TIMEOUT).await?;

    Ok(api_response
        .result
        .releases
        .into_iter()
        .map(|release| {
            (
                release.name.clone(),
                NodeMetadata {
                    major: release.name,
                    latest: release.latest.name,
                    is_lts: release.is_lts,
                    is_eol: release.is_eol,
                },
            )
        })
        .collect())
}

/// Downloads and installs a Node.js version.
pub async fn download_node_internal(
    emitter: &EventEmitter,
    progress_fn: &impl Fn(&DownloadProgress),
    pool: &SqlitePool,
    major: &str,
    metadata: &HashMap<String, NodeMetadata>,
) -> Result<()> {
    info!("[Node Download] Starting download of Node.js {}...", major);

    emit_install_phase(emitter, SERVICE_ID, InstallPhase::Requested);

    let node_path = paths::node_binary_path(major)?;

    if node_repo::is_node_version_installed(pool, major).await? && node_path.exists() {
        return Err(ServiceError::AlreadyInstalled(format!(
            "{} {}",
            DISPLAY_NAME, major
        )));
    }

    let version_meta = metadata
        .get(major)
        .ok_or_else(|| InfraError::Download(format!("Node.js {} not found in metadata", major)))?;

    let version = &version_meta.latest;
    let archive = archive_name(version);
    let url = format!("{}/v{}/{}", NODEJS_DIST_URL, version, archive);
    info!("[Node Download] Downloading from: {}", url);

    emit_install_phase(emitter, SERVICE_ID, InstallPhase::Downloading);

    let node_dir = paths::bin_dir()?;
    let temp_archive = node_dir.join(format!(
        "node-{}-downloading.{}",
        major,
        paths::archive_extension()
    ));

    tokio::fs::create_dir_all(&node_dir).await?;

    let emitter_for_extract = emitter.clone();
    let dest = node_dir.clone();
    let dest_name = paths::node_version_name(major);
    download_extract_cleanup(
        progress_fn,
        &url,
        &temp_archive,
        Some(major),
        move || emit_install_phase(&emitter_for_extract, SERVICE_ID, InstallPhase::Extracting),
        move |archive| {
            extract_archive(archive, &dest, &dest_name)
                .map_err(|e| InfraError::Download(e.to_string()))
        },
    )
    .await?;

    info!("[Node Download] Download and extraction complete");

    let node_path = paths::node_binary_path(major)?;
    if !node_path.exists() {
        return Err(InfraError::Download(format!(
            "Extraction failed: Node.js binary not created at {}",
            node_path.display()
        ))
        .into());
    }

    let is_first = node_repo::get_installed_node_versions(pool)
        .await?
        .is_empty();
    node_repo::register_node_version(pool, major, version, is_first).await?;
    if is_first {
        node_repo::set_default_node_version(pool, major).await?;
        crate::domain::services::core::markers::set_node_default(major)?;
    }

    info!("[Node Download] Node.js {} installed successfully", major);

    Ok(())
}

/// Returns the installed patch version for a Node.js version (e.g., "22.21.0").
pub async fn get_installed_patch_version(major: &str) -> Option<String> {
    let node_binary = paths::node_binary_path(major).ok()?;

    if !node_binary.exists() {
        return None;
    }

    tokio::task::spawn_blocking(move || {
        let output = silent_cmd(&node_binary).arg("--version").output().ok()?;

        if !output.status.success() {
            return None;
        }

        // Parse "v22.21.0" to extract "22.21.0"
        let stdout = String::from_utf8_lossy(&output.stdout);
        stdout.trim().strip_prefix('v').map(|s| s.to_string())
    })
    .await
    .ok()?
}

/// Removes Node.js binaries only (not the database entry).
pub async fn remove_node_binaries(major: &str) -> Result<()> {
    info!("[Node Remove] Removing Node.js {} binaries...", major);

    let version_dir = paths::node_version_dir(major)?;
    if tokio::fs::try_exists(&version_dir).await.unwrap_or(false) {
        tokio::fs::remove_dir_all(&version_dir).await?;
    }

    info!("[Node Remove] Node.js {} binaries removed", major);
    Ok(())
}
