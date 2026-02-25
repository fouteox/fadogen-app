//! PHP download and extraction module.
//!
//! Handles:
//! - Extraction of bundled PHP archive at first launch
//! - Download of optional PHP versions
//! - Removal of downloaded PHP versions
//!
//! All platforms download from the binaries server.
//! - macOS/Linux: tar.gz, PHP-FPM
//! - Windows: zip, PHP-CGI

use std::collections::HashMap;
use std::fs::File;
use std::path::Path;

use log::{debug, error, info};
use sqlx::SqlitePool;

use super::config::ensure_php_ini;
use super::model::{DISPLAY_NAME, PhpVersionMeta, SERVICE_ID};
use super::repository as php_repo;
use crate::domain::services::error::{Result, ServiceError};
use crate::infra::download::DownloadProgress;
use crate::infra::error::InfraError;
#[cfg(unix)]
use crate::infra::set_executable;
use crate::infra::{
    BINARIES_BASE_URL, DOWNLOAD_TIMEOUT, archive_extension_from_filename, download_extract_cleanup,
    fetch_json, paths,
};
use crate::shared::event_emitter::EventEmitter;
use crate::shared::events::{InstallPhase, emit_install_phase};

/// Returns the PHP metadata URL for the current platform and architecture.
fn metadata_url() -> String {
    format!(
        "{}/metadata-php-{}-{}.json",
        BINARIES_BASE_URL,
        paths::platform_name(),
        paths::arch_name()
    )
}

/// Builds the download URL for a PHP version.
fn build_download_url(version_meta: &PhpVersionMeta) -> String {
    format!("{}/{}", BINARIES_BASE_URL, version_meta.filename)
}

/// Extracts the bundled PHP archive at first launch.
pub async fn ensure_bundled_php_extracted(pool: &SqlitePool, bundled_version: &str) -> Result<()> {
    let bin_dir = paths::bin_dir()?;
    let check_binary = paths::php_binary_path(bundled_version, paths::php_sapi_type())?;

    // Extract only if needed
    if !check_binary.exists() {
        info!(
            "[PHP Extract] Extracting bundled PHP {}...",
            bundled_version
        );

        let archive_name = format!("php-{}.{}", bundled_version, paths::archive_extension());
        let archive_path = paths::resolve_resource(&format!("resources/{}", archive_name))?;

        let archive = archive_path.clone();
        let dest = bin_dir.clone();
        tokio::task::spawn_blocking(move || extract_archive(&archive, &dest))
            .await
            .map_err(|e| InfraError::Download(format!("Task join error: {}", e)))??;

        info!(
            "[PHP Extract] PHP {} extracted successfully",
            bundled_version
        );
    } else {
        debug!(
            "[PHP Extract] PHP {} already extracted at {}",
            bundled_version,
            check_binary.display()
        );
    }

    if !php_repo::is_php_version_installed(pool, bundled_version).await? {
        php_repo::register_php_version(pool, bundled_version).await?;
        php_repo::set_default_php_version(pool, bundled_version).await?;
        crate::domain::services::core::markers::set_php_default(bundled_version)?;
    }

    ensure_php_ini(bundled_version)?;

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
        extract_tar_gz(archive_path, dest_dir)
    }
}

/// Extracts the major.minor version from an archive filename.
/// Returns None if the version cannot be extracted.
fn extract_version_from_filename(archive_path: &Path) -> Option<String> {
    let filename = archive_path.file_name().and_then(|s| s.to_str())?;

    // Match pattern: php-X.Y or php-X.Y.Z
    let start = filename.strip_prefix("php-")?;
    let version_part: String = start
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();

    let parts: Vec<&str> = version_part.split('.').collect();
    if parts.len() >= 2 {
        Some(format!("{}{}", parts[0], parts[1]))
    } else {
        None
    }
}

/// Extracts a tar.gz archive to a version subdirectory.
fn extract_tar_gz(archive_path: &Path, dest_dir: &Path) -> Result<()> {
    use flate2::read::GzDecoder;
    use tar::Archive;

    let version_short = extract_version_from_filename(archive_path).ok_or_else(|| {
        InfraError::Download(format!(
            "Could not extract PHP version from filename: {}",
            archive_path.display()
        ))
    })?;
    let version_dir = dest_dir.join(format!("php{}", version_short));

    std::fs::create_dir_all(&version_dir)?;

    let file = File::open(archive_path)?;
    let decoder = GzDecoder::new(file);
    let mut archive = Archive::new(decoder);

    for entry in archive.entries()? {
        let mut entry = entry?;
        let path = entry.path()?;
        let path_str = path.to_string_lossy().to_string();

        if path_str.is_empty() {
            continue;
        }

        let filename = path
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();

        let is_dir = entry.header().entry_type().is_dir();

        // Determine the destination path within the version directory
        let dest_path = if filename == "php-fpm" || filename == "php-cli" {
            version_dir.join(&filename)
        } else if path_str.contains("extensions/") || filename.ends_with(".so") {
            version_dir.join("extensions").join(&filename)
        } else {
            continue;
        };

        if is_dir {
            std::fs::create_dir_all(&dest_path)?;
        } else {
            if let Some(parent) = dest_path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            entry.unpack(&dest_path)?;

            #[cfg(unix)]
            {
                if filename.starts_with("php") && !filename.contains('.') {
                    set_executable(&dest_path)?;
                }
            }
        }
    }

    Ok(())
}

/// Extracts a zip archive to a destination directory (Windows).
fn extract_zip(archive_path: &Path, dest_dir: &Path) -> Result<()> {
    let version_short = extract_version_from_filename(archive_path).ok_or_else(|| {
        InfraError::Download(format!(
            "Could not extract PHP version from filename: {}",
            archive_path.display()
        ))
    })?;

    let file = File::open(archive_path)?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|e| InfraError::Download(format!("Failed to open zip: {}", e)))?;

    // Create temp directory for extraction
    let temp_dir = dest_dir.join("php-extract-temp");
    if temp_dir.exists() {
        std::fs::remove_dir_all(&temp_dir)?;
    }
    std::fs::create_dir_all(&temp_dir)?;

    // Extract to temp directory
    archive
        .extract(&temp_dir)
        .map_err(|e| InfraError::Download(format!("Failed to extract zip: {}", e)))?;

    // Check if content is in a subfolder or directly in temp_dir
    let temp_contents: Vec<_> = std::fs::read_dir(&temp_dir)?
        .filter_map(|e| e.ok())
        .collect();

    // Look for a php-* subfolder
    let subfolder = temp_contents.iter().find(|e| {
        let name = e.file_name();
        let name_str = name.to_string_lossy();
        name_str.starts_with("php-") && e.path().is_dir()
    });

    let source_dir = if let Some(sub) = subfolder {
        sub.path()
    } else {
        temp_dir.clone()
    };

    // Final destination: php84/
    let version_dir = dest_dir.join(format!("php{}", version_short));
    if version_dir.exists() {
        std::fs::remove_dir_all(&version_dir)?;
    }

    // Move content to version directory
    if subfolder.is_some() {
        std::fs::rename(&source_dir, &version_dir)?;
        let _ = std::fs::remove_dir_all(&temp_dir);
    } else {
        std::fs::rename(&temp_dir, &version_dir)?;
    }

    Ok(())
}

/// Fetches available PHP versions from the metadata server.
pub async fn fetch_metadata() -> Result<HashMap<String, PhpVersionMeta>> {
    let url = metadata_url();
    debug!("[PHP Download] Fetching metadata from: {}", url);
    Ok(fetch_json(&url, DOWNLOAD_TIMEOUT).await?)
}

/// Downloads and installs a PHP version.
pub async fn download_php_internal(
    emitter: &EventEmitter,
    progress_fn: &impl Fn(&DownloadProgress),
    pool: &SqlitePool,
    version: &str,
    metadata: &HashMap<String, PhpVersionMeta>,
) -> Result<()> {
    info!("[PHP Download] Starting download of PHP {}...", version);

    emit_install_phase(emitter, SERVICE_ID, InstallPhase::Requested);

    let sapi_type = paths::php_sapi_type();
    let sapi_path = paths::php_binary_path(version, sapi_type)?;

    if php_repo::is_php_version_installed(pool, version).await? && sapi_path.exists() {
        return Err(ServiceError::AlreadyInstalled(format!(
            "{} {}",
            DISPLAY_NAME, version
        )));
    }

    let version_meta = metadata
        .get(version)
        .ok_or_else(|| InfraError::Download(format!("PHP {} not found in metadata", version)))?;

    if version_meta.is_eol {
        return Err(InfraError::Download(format!(
            "PHP {} is end-of-life and not available",
            version
        ))
        .into());
    }

    let url = build_download_url(version_meta);
    info!("[PHP Download] Downloading from: {}", url);

    emit_install_phase(emitter, SERVICE_ID, InstallPhase::Downloading);

    let bin_dir = paths::bin_dir()?;
    let actual_extension = archive_extension_from_filename(&version_meta.filename);
    let temp_archive = bin_dir.join(format!("php-{}-downloading.{}", version, actual_extension));

    tokio::fs::create_dir_all(&bin_dir).await?;

    let emitter_for_extract = emitter.clone();
    let dest = bin_dir.clone();
    download_extract_cleanup(
        progress_fn,
        &url,
        &temp_archive,
        Some(version),
        move || emit_install_phase(&emitter_for_extract, SERVICE_ID, InstallPhase::Extracting),
        move |archive| {
            extract_archive(archive, &dest).map_err(|e| InfraError::Download(e.to_string()))
        },
    )
    .await?;

    info!("[PHP Download] Download and extraction complete");

    debug!(
        "[PHP Download] Checking for binary at: {}",
        sapi_path.display()
    );
    if !sapi_path.exists() {
        if let Ok(entries) = std::fs::read_dir(&bin_dir) {
            let files: Vec<_> = entries
                .filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().to_string())
                .collect();
            error!("[PHP Download] Files in binaries dir: {:?}", files);
        }
        return Err(InfraError::Download(format!(
            "Extraction failed: PHP binary not created at {}",
            sapi_path.display()
        ))
        .into());
    }

    ensure_php_ini(version)?;

    info!("[PHP Download] Registering PHP {} in database...", version);
    php_repo::register_php_version(pool, version).await?;

    info!("[PHP Download] PHP {} installed successfully", version);

    Ok(())
}

/// Returns the installed patch version for a PHP version (e.g., "8.4.17").
pub async fn get_installed_patch_version(version: &str) -> Option<String> {
    let php_cli = paths::php_binary_path(version, "cli").ok()?;

    if !php_cli.exists() {
        return None;
    }

    let version_str = version.to_string();

    tokio::task::spawn_blocking(move || {
        let output = paths::php_command(&version_str)
            .ok()?
            .arg("-v")
            .output()
            .ok()?;

        if !output.status.success() {
            return None;
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        let first_line = stdout.lines().next()?;

        first_line
            .strip_prefix("PHP ")?
            .split_whitespace()
            .next()
            .map(|s| s.to_string())
    })
    .await
    .ok()?
}

/// Removes PHP binaries only (not the database entry or config).
pub async fn remove_php_binaries(version: &str) -> Result<()> {
    info!("[PHP Remove] Removing PHP {} binaries...", version);

    #[cfg(windows)]
    {
        let version_dir = paths::php_version_dir(version)?;
        if !tokio::fs::try_exists(&version_dir).await.unwrap_or(false) {
            return Ok(());
        }

        // Backup php.ini if it exists
        let ini_path = version_dir.join("php.ini");
        let ini_backup = version_dir.join("php.ini.backup");
        let had_ini = if tokio::fs::try_exists(&ini_path).await.unwrap_or(false) {
            tokio::fs::rename(&ini_path, &ini_backup).await?;
            true
        } else {
            false
        };

        // Remove all contents except backup
        let mut entries = tokio::fs::read_dir(&version_dir).await?;
        while let Some(entry) = entries.next_entry().await? {
            let path = entry.path();
            if path
                .file_name()
                .map(|n| n == "php.ini.backup")
                .unwrap_or(false)
            {
                continue;
            }
            if entry.file_type().await?.is_dir() {
                tokio::fs::remove_dir_all(&path).await?;
            } else {
                tokio::fs::remove_file(&path).await?;
            }
        }

        // Restore php.ini
        if had_ini {
            tokio::fs::rename(&ini_backup, &ini_path).await?;
            debug!("[PHP Remove] Preserved php.ini for version {}", version);
        }
    }

    #[cfg(not(windows))]
    {
        for binary_type in [paths::php_sapi_type(), "cli"] {
            let path = paths::php_binary_path(version, binary_type)?;
            if tokio::fs::try_exists(&path).await.unwrap_or(false) {
                tokio::fs::remove_file(&path).await?;
            }
        }

        let ext_dir = paths::extensions_dir(version)?;
        if tokio::fs::try_exists(&ext_dir).await.unwrap_or(false) {
            tokio::fs::remove_dir_all(&ext_dir).await?;
        }
    }

    info!("[PHP Remove] PHP {} binaries removed", version);
    Ok(())
}
