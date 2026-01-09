//! PHP download and extraction module.
//!
//! Handles:
//! - Extraction of bundled PHP archive at first launch
//! - Download of optional PHP versions from binaries.fadogen.app
//! - Removal of downloaded PHP versions
//!
//! Platform differences:
//! - macOS/Linux: tar.gz archives, PHP-FPM
//! - Windows: zip archives, PHP-CGI

use crate::db;
use crate::error::{AppError, Result};
use crate::paths;
use crate::php::BUNDLED_VERSION;
use crate::AppState;
use log::{debug, error, info};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use std::fs::File;
use std::path::Path;
use tauri::{AppHandle, Emitter, Manager, State};

// ============================================================================
// CONSTANTS
// ============================================================================

const METADATA_URL: &str = "https://binaries.fadogen.app/metadata-php.json";
const BINARIES_BASE_URL: &str = "https://binaries.fadogen.app";

// ============================================================================
// MODELS
// ============================================================================

/// PHP version metadata from the server.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PhpVersionMeta {
    pub latest: String,
    pub filename: String,
    #[serde(rename = "isEol")]
    pub is_eol: bool,
}

/// Download progress event payload.
#[derive(Debug, Clone, Serialize)]
pub struct DownloadProgress {
    pub version: String,
    pub bytes_downloaded: u64,
    pub total_bytes: u64,
    pub percentage: u8,
}

// ============================================================================
// PLATFORM HELPERS
// ============================================================================

/// Returns the archive extension based on platform.
#[cfg(windows)]
fn archive_extension() -> &'static str {
    "zip"
}

#[cfg(not(windows))]
fn archive_extension() -> &'static str {
    "tar.gz"
}

// ============================================================================
// BUNDLED PHP EXTRACTION
// ============================================================================

/// Extracts the bundled PHP archive at first launch.
/// Called during app setup.
pub async fn ensure_bundled_php_extracted(app: &AppHandle, pool: &SqlitePool) -> Result<()> {
    let binaries_dir = paths::binaries_dir()?;

    // Check for the appropriate binary based on platform (uses php_sapi_type)
    let check_binary = paths::php_binary_path(BUNDLED_VERSION, paths::php_sapi_type())?;

    // Skip if already extracted
    if check_binary.exists() {
        debug!(
            "[PHP Extract] PHP {} already extracted at {}",
            BUNDLED_VERSION,
            check_binary.display()
        );

        // Ensure it's registered in DB
        if !db::is_php_version_installed(pool, BUNDLED_VERSION).await? {
            db::register_php_version(pool, BUNDLED_VERSION).await?;
        }
        return Ok(());
    }

    info!(
        "[PHP Extract] Extracting bundled PHP {}...",
        BUNDLED_VERSION
    );

    // Get archive path from resources
    let archive_name = format!("php-{}.{}", BUNDLED_VERSION, archive_extension());

    // Try production path first (bundled resources)
    let resource_dir = app
        .path()
        .resource_dir()
        .map_err(|e| AppError::Path(format!("Could not get resource dir: {}", e)))?;
    let mut archive_path = resource_dir.join(&archive_name);

    // Fallback for dev mode: check src-tauri/resources/
    if !archive_path.exists() {
        let dev_path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("resources")
            .join(&archive_name);
        if dev_path.exists() {
            debug!("[PHP Extract] Using dev path: {}", dev_path.display());
            archive_path = dev_path;
        }
    }

    if !archive_path.exists() {
        return Err(AppError::PhpNotFound(format!(
            "Bundled PHP archive not found at {}",
            archive_path.display()
        )));
    }

    // Extract archive based on platform
    extract_archive(&archive_path, &binaries_dir)?;

    // Register in database
    db::register_php_version(pool, BUNDLED_VERSION).await?;

    info!(
        "[PHP Extract] PHP {} extracted successfully",
        BUNDLED_VERSION
    );

    Ok(())
}

/// Extracts an archive (tar.gz or zip) to a destination directory.
fn extract_archive(archive_path: &Path, dest_dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dest_dir)?;

    let extension = archive_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");

    if extension == "zip" {
        extract_zip(archive_path, dest_dir)
    } else {
        // Assume tar.gz
        extract_tar_gz(archive_path, dest_dir)
    }
}

/// Extracts a tar.gz archive to a destination directory.
/// Handles renaming php-fpm/php-cli to php84-fpm/php84-cli based on version.
fn extract_tar_gz(archive_path: &Path, dest_dir: &Path) -> Result<()> {
    use flate2::read::GzDecoder;
    use tar::Archive;

    // Extract version from archive name (e.g., php-8.4.tar.gz -> 84)
    let version_short = archive_path
        .file_stem()
        .and_then(|s| s.to_str())
        .and_then(|s| s.strip_prefix("php-"))
        .and_then(|s| s.strip_suffix(".tar")) // Handle .tar.gz double extension
        .map(|v| v.replace('.', ""))
        .unwrap_or_else(|| "84".to_string());

    let file = File::open(archive_path)?;
    let decoder = GzDecoder::new(file);
    let mut archive = Archive::new(decoder);

    // Extract all files
    for entry in archive.entries()? {
        let mut entry = entry?;
        let path = entry.path()?;
        let path_str = path.to_string_lossy();

        // Skip empty paths
        if path_str.is_empty() {
            continue;
        }

        // Determine the destination path, renaming binaries as needed
        let dest_path = if path_str == "php-fpm" || path_str == "php-cli" {
            // Rename php-fpm -> php84-fpm, php-cli -> php84-cli
            let binary_type = path_str.strip_prefix("php-").unwrap();
            dest_dir.join(format!("php{}-{}", version_short, binary_type))
        } else if path_str.starts_with("extensions/") {
            // Keep extensions in a versioned directory
            let ext_name = path_str.strip_prefix("extensions/").unwrap();
            dest_dir.join(format!("extensions-{}", version_short)).join(ext_name)
        } else {
            dest_dir.join(path.as_ref())
        };

        if entry.header().entry_type().is_dir() {
            std::fs::create_dir_all(&dest_path)?;
        } else {
            if let Some(parent) = dest_path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            entry.unpack(&dest_path)?;

            // Make executables executable (Unix only)
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let name = dest_path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy();
                if name.starts_with("php") && !name.contains('.') {
                    let mut perms = std::fs::metadata(&dest_path)?.permissions();
                    perms.set_mode(0o755);
                    std::fs::set_permissions(&dest_path, perms)?;
                }
            }
        }
    }

    Ok(())
}

/// Extracts a zip archive to a destination directory.
fn extract_zip(archive_path: &Path, dest_dir: &Path) -> Result<()> {
    let file = File::open(archive_path)?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|e| AppError::Download(format!("Failed to open zip: {}", e)))?;

    for i in 0..archive.len() {
        let mut file = archive
            .by_index(i)
            .map_err(|e| AppError::Download(format!("Failed to read zip entry: {}", e)))?;
        let outpath = match file.enclosed_name() {
            Some(path) => {
                // Skip the top-level directory (php-8.4/)
                let stripped: std::path::PathBuf = path.components().skip(1).collect();
                if stripped.as_os_str().is_empty() {
                    continue;
                }
                dest_dir.join(stripped)
            }
            None => continue,
        };

        if file.name().ends_with('/') {
            std::fs::create_dir_all(&outpath)?;
        } else {
            if let Some(parent) = outpath.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let mut outfile = File::create(&outpath)?;
            std::io::copy(&mut file, &mut outfile)?;
        }

        // Set permissions on Unix
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Some(mode) = file.unix_mode() {
                std::fs::set_permissions(&outpath, std::fs::Permissions::from_mode(mode))?;
            }
        }
    }

    Ok(())
}

// ============================================================================
// PHP DOWNLOAD
// ============================================================================

/// Fetches available PHP versions from the metadata server.
async fn fetch_metadata() -> Result<std::collections::HashMap<String, PhpVersionMeta>> {
    let response = reqwest::get(METADATA_URL).await.map_err(|e| {
        error!("[PHP Download] Failed to fetch metadata: {}", e);
        AppError::Download(format!("Failed to fetch metadata: {}", e))
    })?;

    let metadata = response.json().await.map_err(|e| {
        error!("[PHP Download] Failed to parse metadata: {}", e);
        AppError::Download(format!("Failed to parse metadata: {}", e))
    })?;

    Ok(metadata)
}

/// Downloads and installs a PHP version.
async fn download_php_internal(app: &AppHandle, pool: &SqlitePool, version: &str) -> Result<()> {
    info!("[PHP Download] Starting download of PHP {}...", version);

    // Check if already installed
    if db::is_php_version_installed(pool, version).await? {
        return Err(AppError::Download(format!(
            "PHP {} is already installed",
            version
        )));
    }

    // Fetch metadata
    let metadata = fetch_metadata().await?;
    let version_meta = metadata
        .get(version)
        .ok_or_else(|| AppError::Download(format!("PHP {} not found in metadata", version)))?;

    if version_meta.is_eol {
        return Err(AppError::Download(format!(
            "PHP {} is end-of-life and not available",
            version
        )));
    }

    let url = format!("{}/{}", BINARIES_BASE_URL, version_meta.filename);
    info!("[PHP Download] Downloading from {}", url);

    // Download with progress
    let response = reqwest::get(&url)
        .await
        .map_err(|e| AppError::Download(format!("Download failed: {}", e)))?;

    let total_bytes = response.content_length().unwrap_or(0);
    let mut bytes_downloaded: u64 = 0;

    // Create temp file
    let binaries_dir = paths::binaries_dir()?;
    let temp_archive = binaries_dir.join(format!("php-{}.{}.tmp", version, archive_extension()));

    let mut file = File::create(&temp_archive)?;
    let mut stream = response.bytes_stream();

    use futures_util::StreamExt;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| AppError::Download(format!("Download error: {}", e)))?;
        std::io::copy(&mut chunk.as_ref(), &mut file)?;

        bytes_downloaded += chunk.len() as u64;

        // Emit progress event
        let percentage = if total_bytes > 0 {
            ((bytes_downloaded as f64 / total_bytes as f64) * 100.0) as u8
        } else {
            0
        };

        let _ = app.emit(
            "php-download-progress",
            DownloadProgress {
                version: version.to_string(),
                bytes_downloaded,
                total_bytes,
                percentage,
            },
        );
    }

    drop(file);
    info!("[PHP Download] Download complete, extracting...");

    // Extract archive
    extract_archive(&temp_archive, &binaries_dir)?;

    // Clean up temp file
    let _ = std::fs::remove_file(&temp_archive);

    // Register in database
    db::register_php_version(pool, version).await?;

    // Emit completion event
    let _ = app.emit("php-download-complete", version);

    info!("[PHP Download] PHP {} installed successfully", version);

    Ok(())
}

/// Removes a PHP version.
async fn remove_php_internal(pool: &SqlitePool, version: &str) -> Result<()> {
    info!("[PHP Remove] Removing PHP {}...", version);

    // Check if installed
    if !db::is_php_version_installed(pool, version).await? {
        return Err(AppError::PhpNotFound(format!(
            "PHP {} is not installed",
            version
        )));
    }

    // Remove binaries (sapi type + cli)
    for binary_type in [paths::php_sapi_type(), "cli"] {
        let path = paths::php_binary_path(version, binary_type)?;
        if path.exists() {
            std::fs::remove_file(&path)?;
        }
    }

    // Remove extensions directory
    let ext_dir = paths::extensions_dir(version)?;
    if ext_dir.exists() {
        std::fs::remove_dir_all(&ext_dir)?;
    }

    // Remove from database
    db::unregister_php_version(pool, version).await?;

    info!("[PHP Remove] PHP {} removed successfully", version);

    Ok(())
}

// ============================================================================
// TAURI COMMANDS
// ============================================================================

/// Downloads and installs a PHP version.
#[tauri::command]
pub async fn download_php_version(
    app: AppHandle,
    version: String,
    state: State<'_, AppState>,
) -> Result<()> {
    download_php_internal(&app, &state.db, &version).await
}

/// Removes an installed PHP version.
#[tauri::command]
pub async fn remove_php_version(version: String, state: State<'_, AppState>) -> Result<()> {
    remove_php_internal(&state.db, &version).await
}

/// Gets available PHP versions from the server.
#[tauri::command]
pub async fn get_available_php_versions() -> Result<Vec<String>> {
    let metadata = fetch_metadata().await?;
    let versions: Vec<String> = metadata
        .into_iter()
        .filter(|(_, meta)| !meta.is_eol)
        .map(|(version, _)| version)
        .collect();
    Ok(versions)
}
