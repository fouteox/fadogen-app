//! Node.js download and extraction module.
//!
//! Handles:
//! - Extraction of bundled Node.js archive at first launch
//! - Download of additional Node.js versions
//! - Removal of Node.js versions

use super::model::{EndOfLifeAPIResponse, NodeMetadata};
use crate::error::{AppError, Result};
use super::repository as node_repo;
use crate::domain::projects::repository as project_repo;
use crate::infrastructure::{
    create_download_client, download_with_progress, fetch_json, paths,
};
#[cfg(unix)]
use crate::infrastructure::set_executable;
use log::{debug, info};
use sqlx::SqlitePool;
use std::collections::HashMap;
use std::path::Path;
use tauri::{AppHandle, Emitter, Manager};

const NODEJS_DIST_URL: &str = "https://nodejs.org/dist";
const ENDOFLIFE_API_URL: &str = "https://endoflife.date/api/v1/products/nodejs";
const DOWNLOAD_TIMEOUT: u64 = 300;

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

// ============================================================================
// BUNDLED NODE.JS EXTRACTION
// ============================================================================

/// Extracts the bundled Node.js archive at first launch.
pub async fn ensure_bundled_node_extracted(
    app: &AppHandle,
    pool: &SqlitePool,
    bundled_version: &str,
) -> Result<()> {
    let check_binary = paths::node_binary_path(bundled_version)?;

    if !check_binary.exists() {
        // Skip if app already initialized (user deliberately removed bundled version)
        if !node_repo::get_installed_node_versions(pool).await?.is_empty() {
            info!(
                "[Node Extract] Bundled Node.js {} was removed by user, skipping re-extraction",
                bundled_version
            );
            return Ok(());
        }

        info!(
            "[Node Extract] Extracting bundled Node.js {}...",
            bundled_version
        );

        let archive_name = format!("node-{}.{}", bundled_version, paths::archive_extension());
        let resource_dir = app
            .path()
            .resource_dir()
            .map_err(|e| AppError::Path(format!("Could not get resource dir: {}", e)))?;
        let mut archive_path = resource_dir.join(&archive_name);

        // Fallback for dev mode
        if !archive_path.exists() {
            let dev_path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("resources")
                .join(&archive_name);
            if dev_path.exists() {
                debug!("[Node Extract] Using dev path: {}", dev_path.display());
                archive_path = dev_path;
            }
        }

        if !archive_path.exists() {
            return Err(AppError::Download(format!(
                "Bundled Node.js archive not found at {}",
                archive_path.display()
            )));
        }

        let archive = archive_path.clone();
        let dest = paths::bin_dir()?;
        let dest_name = paths::node_version_name(bundled_version);
        tokio::task::spawn_blocking(move || extract_archive(&archive, &dest, &dest_name))
            .await
            .map_err(|e| AppError::Download(format!("Task join error: {}", e)))??;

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

    // Get the installed patch version
    let minor = get_installed_patch_version(bundled_version)
        .await
        .unwrap_or_else(|| format!("{}.0.0", bundled_version));

    // Finalization (always run, idempotent)
    if !node_repo::is_node_version_installed(pool, bundled_version).await? {
        let is_first = node_repo::get_installed_node_versions(pool).await?.is_empty();
        node_repo::register_node_version(pool, bundled_version, &minor, is_first).await?;
        if is_first {
            node_repo::set_default_node_version(pool, bundled_version).await?;
            paths::set_default_node_marker(bundled_version)?;
        }
    }

    Ok(())
}

/// Extracts an archive (tar.gz or zip) to a destination directory.
fn extract_archive(archive_path: &Path, dest_dir: &Path, major: &str) -> Result<()> {
    std::fs::create_dir_all(dest_dir)?;

    #[allow(unused_variables)]
    let version_dir = crate::infrastructure::extract_archive(archive_path, dest_dir, major, true)?;

    // Set executable permissions on Unix
    #[cfg(unix)]
    {
        let bin_dir = version_dir.join("bin");
        if bin_dir.exists() {
            for entry in std::fs::read_dir(&bin_dir)?.flatten() {
                let path = entry.path();
                if path.is_file() {
                    set_executable(&path)?;
                }
            }
        }
    }

    Ok(())
}

// ============================================================================
// NODE.JS METADATA
// ============================================================================

/// Fetches available Node.js versions from endoflife.date API.
pub async fn fetch_metadata() -> Result<HashMap<String, NodeMetadata>> {
    debug!("[Node Download] Fetching metadata from: {}", ENDOFLIFE_API_URL);

    let api_response: EndOfLifeAPIResponse = fetch_json(ENDOFLIFE_API_URL, DOWNLOAD_TIMEOUT).await?;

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

// ============================================================================
// NODE.JS DOWNLOAD
// ============================================================================

/// Downloads and installs a Node.js version.
pub async fn download_node_internal(
    app: &AppHandle,
    pool: &SqlitePool,
    major: &str,
) -> Result<()> {
    info!("[Node Download] Starting download of Node.js {}...", major);

    let node_path = paths::node_binary_path(major)?;

    // Check if already installed
    if node_repo::is_node_version_installed(pool, major).await? && node_path.exists() {
        return Err(AppError::Download(format!(
            "Node.js {} is already installed",
            major
        )));
    }

    // Fetch metadata to get the latest version
    let metadata = fetch_metadata().await?;
    let version_meta = metadata
        .get(major)
        .ok_or_else(|| AppError::Download(format!("Node.js {} not found in metadata", major)))?;

    let version = &version_meta.latest;
    let archive = archive_name(version);
    let url = format!("{}/v{}/{}", NODEJS_DIST_URL, version, archive);
    info!("[Node Download] Downloading from: {}", url);

    // Download with progress
    let node_dir = paths::bin_dir()?;
    let temp_archive = node_dir.join(format!(
        "node-{}-downloading.{}",
        major,
        paths::archive_extension()
    ));

    tokio::fs::create_dir_all(&node_dir).await?;

    let client = create_download_client(DOWNLOAD_TIMEOUT)?;
    download_with_progress(
        app,
        &client,
        &url,
        &temp_archive,
        "node-download-progress",
        Some(major),
    )
    .await?;

    info!("[Node Download] Download complete, extracting...");

    // Extract archive
    let archive = temp_archive.clone();
    let dest = node_dir.clone();
    let dest_name = paths::node_version_name(major);
    tokio::task::spawn_blocking(move || extract_archive(&archive, &dest, &dest_name))
        .await
        .map_err(|e| AppError::Download(format!("Task join error: {}", e)))??;
    info!("[Node Download] Extraction complete");

    // Clean up temp file
    let _ = tokio::fs::remove_file(&temp_archive).await;

    // Verify extraction succeeded
    let node_path = paths::node_binary_path(major)?;
    if !node_path.exists() {
        return Err(AppError::Download(format!(
            "Extraction failed: Node.js binary not created at {}",
            node_path.display()
        )));
    }

    // Register in database
    let is_first = node_repo::get_installed_node_versions(pool).await?.is_empty();
    node_repo::register_node_version(pool, major, version, is_first).await?;
    if is_first {
        node_repo::set_default_node_version(pool, major).await?;
        paths::set_default_node_marker(major)?;
    }

    // Emit completion event
    let _ = app.emit("node-download-complete", major);

    info!("[Node Download] Node.js {} installed successfully", major);

    Ok(())
}

/// Returns the installed patch version for a Node.js version (e.g., "22.21.0").
pub async fn get_installed_patch_version(major: &str) -> Option<String> {
    let node_binary = paths::node_binary_path(major).ok()?;

    if !node_binary.exists() {
        return None;
    }

    let result = tokio::task::spawn_blocking(move || {
        let output = std::process::Command::new(&node_binary)
            .arg("--version")
            .output()
            .ok()?;

        if !output.status.success() {
            return None;
        }

        // Parse "v22.21.0" to extract "22.21.0"
        let stdout = String::from_utf8_lossy(&output.stdout);
        stdout.trim().strip_prefix('v').map(|s| s.to_string())
    })
    .await
    .ok()?;

    result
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

/// Removes a Node.js version.
/// Migrates the default version if the removed version was the default.
pub async fn remove_node_internal(pool: &SqlitePool, major: &str) -> Result<Vec<crate::domain::projects::Project>> {
    use crate::domain::projects::versions_file::sync_tool_versions_for_projects;

    info!("[Node Remove] Removing Node.js {}...", major);

    if !node_repo::is_node_version_installed(pool, major).await? {
        return Err(AppError::Download(format!(
            "Node.js {} is not installed",
            major
        )));
    }

    let affected_project_ids: Vec<String> = project_repo::get_projects_by_node_version(pool, major)
        .await?
        .into_iter()
        .map(|p| p.id)
        .collect();

    let current_default = node_repo::get_default_node_version(pool).await?;

    remove_node_binaries(major).await?;
    node_repo::unregister_node_version(pool, major).await?;

    // Migrate default version if needed
    if current_default.as_deref() == Some(major) {
        let installed = node_repo::get_installed_node_versions(pool).await?;
        if let Some((highest_major, _)) = installed.first() {
            info!(
                "[Node Remove] Default version {} removed, migrating to {}",
                major, highest_major
            );
            node_repo::set_default_node_version(pool, highest_major).await?;
            paths::set_default_node_marker(highest_major)?;
        } else {
            info!("[Node Remove] No versions left, removing default marker");
            paths::remove_default_marker("node")?;
        }
    }

    let reset_count = project_repo::reset_projects_node_version(pool, major).await?;

    let updated_projects = if reset_count > 0 {
        info!(
            "[Node Remove] Reset {} project(s) from Node {} to default",
            reset_count, major
        );
        sync_tool_versions_for_projects(pool, affected_project_ids, "Node Remove").await
    } else {
        Vec::new()
    };

    info!("[Node Remove] Node.js {} removed successfully", major);

    Ok(updated_projects)
}
