//! PHP download and extraction module.
//!
//! Handles:
//! - Extraction of bundled PHP archive at first launch
//! - Download of optional PHP versions
//! - Removal of downloaded PHP versions
//!
//! Platform differences:
//! - macOS/Linux: tar.gz from binaries.fadogen.app, PHP-FPM
//! - Windows: zip from windows.php.net, PHP-CGI

use super::model::{DownloadProgress, PhpVersionMeta, BUNDLED_VERSION};
use crate::error::{AppError, Result};
use crate::infrastructure::{db, paths};
use log::{debug, error, info};
use reqwest::Client;
use sqlx::SqlitePool;
use std::collections::HashMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use tokio::io::AsyncWriteExt;

#[cfg(not(windows))]
const BINARIES_BASE_URL: &str = "https://binaries.fadogen.app";

/// Creates an HTTP client with configured timeouts.
/// Created on-demand rather than statically to ensure proper TLS initialization.
fn create_http_client() -> Result<Client> {
    Client::builder()
        .timeout(Duration::from_secs(300)) // 5 min pour gros fichiers
        .connect_timeout(Duration::from_secs(30))
        .user_agent("Fadogen/1.0")
        .build()
        .map_err(|e| AppError::Download(format!("Failed to create HTTP client: {}", e)))
}

/// Returns the PHP metadata URL for the current platform and architecture.
fn metadata_url() -> String {
    #[cfg(windows)]
    {
        // Windows: use official PHP releases API
        "https://windows.php.net/downloads/releases/releases.json".to_string()
    }
    #[cfg(not(windows))]
    {
        let platform = if cfg!(target_os = "macos") {
            "darwin"
        } else {
            "linux"
        };
        let arch = if cfg!(target_arch = "aarch64") {
            "arm64"
        } else {
            "x86_64"
        };
        format!(
            "{}/metadata-php-{}-{}.json",
            BINARIES_BASE_URL, platform, arch
        )
    }
}

/// Builds the download URL for a PHP version.
/// - macOS/Linux: binaries.fadogen.app
/// - Windows: windows.php.net (official PHP downloads)
fn build_download_url(version_meta: &PhpVersionMeta) -> String {
    #[cfg(windows)]
    {
        // Windows: download from official PHP site
        // Format: php-8.4.5-nts-Win32-vs17-x64.zip
        // PHP 8.4+ uses vs17, older versions use vs16
        let major_minor: f32 = version_meta
            .latest
            .split('.')
            .take(2)
            .collect::<Vec<_>>()
            .join(".")
            .parse()
            .unwrap_or(8.4);
        let vs_version = if major_minor >= 8.4 { "vs17" } else { "vs16" };
        format!(
            "https://windows.php.net/downloads/releases/php-{}-nts-Win32-{}-x64.zip",
            version_meta.latest, vs_version
        )
    }
    #[cfg(not(windows))]
    {
        // macOS/Linux: use our binary server
        format!("{}/{}", BINARIES_BASE_URL, version_meta.filename)
    }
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
    let archive_name = format!("php-{}.{}", BUNDLED_VERSION, paths::archive_extension());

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

    // Extract archive based on platform (CPU-intensive, use spawn_blocking)
    let archive = archive_path.clone();
    let dest = binaries_dir.clone();
    tokio::task::spawn_blocking(move || extract_archive(&archive, &dest))
        .await
        .map_err(|e| AppError::Download(format!("Task join error: {}", e)))??;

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

/// Extracts the major.minor version from an archive filename.
/// e.g., "php-8.5.1-arm64.tar.gz" -> "85", "php-8.4.tar.gz" -> "84"
fn extract_version_from_filename(archive_path: &Path) -> String {
    let filename = archive_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");

    // Match pattern: php-X.Y or php-X.Y.Z
    if let Some(start) = filename.strip_prefix("php-") {
        // Take only the major.minor part (e.g., "8.5" from "8.5.1-arm64.tar.gz")
        let version_part: String = start
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == '.')
            .collect();

        // Split by '.' and take first two parts
        let parts: Vec<&str> = version_part.split('.').collect();
        if parts.len() >= 2 {
            return format!("{}{}", parts[0], parts[1]);
        }
    }

    "84".to_string() // Default fallback
}

/// Extracts a tar.gz archive to a destination directory.
fn extract_tar_gz(archive_path: &Path, dest_dir: &Path) -> Result<()> {
    use flate2::read::GzDecoder;
    use tar::Archive;

    let version_short = extract_version_from_filename(archive_path);

    let file = File::open(archive_path)?;
    let decoder = GzDecoder::new(file);
    let mut archive = Archive::new(decoder);

    // Extract all files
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

        // Determine the destination path, renaming binaries as needed
        // Handle both flat archives (php-fpm) and nested archives (php-8.5.1/php-fpm)
        let dest_path = if filename == "php-fpm" || filename == "php-cli" {
            let binary_type = filename.strip_prefix("php-").unwrap();
            dest_dir.join(format!("php{}-{}", version_short, binary_type))
        } else if path_str.contains("extensions/") || filename.ends_with(".so") {
            dest_dir
                .join(format!("extensions-{}", version_short))
                .join(&filename)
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
                use std::os::unix::fs::PermissionsExt;
                if filename.starts_with("php") && !filename.contains('.') {
                    let mut perms = std::fs::metadata(&dest_path)?.permissions();
                    perms.set_mode(0o755);
                    std::fs::set_permissions(&dest_path, perms)?;
                }
            }
        }
    }

    Ok(())
}

/// Extracts a zip archive to a destination directory (Windows).
/// Each PHP version is isolated in its own subdirectory to avoid DLL conflicts.
/// Structure: binaries/php84/php-cli.exe, binaries/php84/ext/*, binaries/php84/*.dll
fn extract_zip(archive_path: &Path, dest_dir: &Path) -> Result<()> {
    let version_short = extract_version_from_filename(archive_path);
    debug!("[PHP Extract ZIP] version_short={}, archive={}", version_short, archive_path.display());

    // Create version-specific directory: binaries/php84/
    let version_dir = dest_dir.join(format!("php{}", version_short));
    std::fs::create_dir_all(&version_dir)?;
    debug!("[PHP Extract ZIP] Version directory: {}", version_dir.display());

    let file = File::open(archive_path)?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|e| AppError::Download(format!("Failed to open zip: {}", e)))?;

    debug!("[PHP Extract ZIP] Archive contains {} entries", archive.len());

    // Detect if zip has a common root directory by checking first non-directory entry
    let has_root_dir = {
        let mut found = false;
        for i in 0..archive.len() {
            if let Ok(file) = archive.by_index(i) {
                let name = file.name();
                if !name.ends_with('/') {
                    // First non-directory entry: check if it contains a path separator
                    found = name.contains('/');
                    break;
                }
            }
        }
        found
    };

    debug!("[PHP Extract ZIP] has_root_dir={}", has_root_dir);

    for i in 0..archive.len() {
        let mut file = archive
            .by_index(i)
            .map_err(|e| AppError::Download(format!("Failed to read zip entry: {}", e)))?;

        let raw_name = file.name().to_string();

        // Skip directories
        if raw_name.ends_with('/') {
            continue;
        }

        let Some(path) = file.enclosed_name() else {
            debug!("[PHP Extract ZIP] Skipping entry with no enclosed name: {}", raw_name);
            continue;
        };

        // Strip root directory if present, otherwise use path as-is
        let effective_path: PathBuf = if has_root_dir {
            path.components().skip(1).collect()
        } else {
            path.to_path_buf()
        };

        if effective_path.as_os_str().is_empty() {
            continue;
        }

        let filename = effective_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        let filename_lower = filename.to_lowercase();
        let path_str = effective_path.to_string_lossy();
        let path_str_lower = path_str.to_lowercase();

        // Debug: log all exe files to see what we're processing
        if filename_lower.ends_with(".exe") {
            debug!("[PHP Extract ZIP] Processing exe: raw='{}' effective='{}' filename='{}'", raw_name, path_str, filename);
        }

        // Map to destination path within version-specific directory
        // No version prefix needed since each version is in its own folder
        let dest_path = if filename_lower == "php.exe" {
            // php.exe -> php84/php-cli.exe
            let p = version_dir.join("php-cli.exe");
            debug!("[PHP Extract ZIP] {} -> {}", filename, p.display());
            p
        } else if filename_lower == "php-cgi.exe" {
            // php-cgi.exe -> php84/php-cgi.exe
            let p = version_dir.join("php-cgi.exe");
            debug!("[PHP Extract ZIP] {} -> {}", filename, p.display());
            p
        } else if path_str_lower.starts_with("ext\\") || path_str_lower.starts_with("ext/") {
            // ext/*.dll -> php84/ext/*.dll
            version_dir.join("ext").join(filename)
        } else if filename_lower.ends_with(".dll") {
            // Runtime DLLs (php8.dll, libcrypto, etc.) -> php84/*.dll
            // This is the critical fix: DLLs stay in version directory
            version_dir.join(filename)
        } else {
            // Skip other files (docs, etc.)
            continue;
        };

        // Create parent directory and extract file
        if let Some(parent) = dest_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut outfile = File::create(&dest_path)?;
        std::io::copy(&mut file, &mut outfile)?;
    }

    Ok(())
}

// ============================================================================
// PHP DOWNLOAD
// ============================================================================

/// Fetches available PHP versions from the metadata server.
pub async fn fetch_metadata() -> Result<HashMap<String, PhpVersionMeta>> {
    let url = metadata_url();
    debug!("[PHP Download] Fetching metadata from: {}", url);

    let client = create_http_client()?;
    let response = client
        .get(&url)
        .send()
        .await
        .map_err(|e| AppError::Download(format!("Failed to fetch metadata: {}", e)))?;

    if !response.status().is_success() {
        return Err(AppError::Download(format!(
            "HTTP {} fetching metadata from {}",
            response.status(),
            url
        )));
    }

    #[cfg(windows)]
    {
        // Windows: parse windows.php.net format
        // Format: { "8.4": { "version": "8.4.5", ... }, "8.3": { "version": "8.3.12", ... } }
        let raw: HashMap<String, serde_json::Value> = response.json().await.map_err(|e| {
            error!("[PHP Download] Failed to parse metadata: {}", e);
            AppError::Download(format!("Failed to parse metadata: {}", e))
        })?;

        let mut metadata = HashMap::new();
        for (short_version, data) in raw {
            // Skip non-version keys
            if !short_version.chars().next().is_some_and(|c| c.is_ascii_digit()) {
                continue;
            }

            if let Some(full_version) = data.get("version").and_then(|v| v.as_str()) {
                metadata.insert(
                    short_version,
                    PhpVersionMeta {
                        latest: full_version.to_string(),
                        filename: String::new(), // Not used on Windows
                        is_eol: false,
                    },
                );
            }
        }
        Ok(metadata)
    }

    #[cfg(not(windows))]
    {
        response.json().await.map_err(|e| {
            error!("[PHP Download] Failed to parse metadata: {}", e);
            AppError::Download(format!("Failed to parse metadata: {}", e))
        })
    }
}

/// Downloads and installs a PHP version.
pub async fn download_php_internal(app: &AppHandle, pool: &SqlitePool, version: &str) -> Result<()> {
    info!("[PHP Download] Starting download of PHP {}...", version);

    let sapi_type = paths::php_sapi_type();
    let sapi_path = paths::php_binary_path(version, sapi_type)?;

    // Check if already installed (DB + binary)
    if db::is_php_version_installed(pool, version).await? && sapi_path.exists() {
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

    let url = build_download_url(version_meta);
    info!("[PHP Download] Downloading from: {}", url);

    // Download with progress
    debug!("[PHP Download] Sending HTTP request...");
    let client = create_http_client()?;
    let mut response = client
        .get(&url)
        .send()
        .await
        .map_err(|e| AppError::Download(format!("Download failed: {}", e)))?;
    debug!("[PHP Download] Response received");

    // Check HTTP status
    let status = response.status();
    if !status.is_success() {
        return Err(AppError::Download(format!(
            "HTTP {} for {}",
            status, url
        )));
    }

    let total_bytes = response.content_length().unwrap_or(0);
    info!("[PHP Download] File size: {} bytes", total_bytes);
    let mut bytes_downloaded: u64 = 0;

    // Create temp file with async I/O and buffering
    // Keep correct extension so extract_archive can detect the format
    let binaries_dir = paths::binaries_dir()?;
    let temp_archive = binaries_dir.join(format!("php-{}-downloading.{}", version, paths::archive_extension()));

    // Ensure directory exists
    tokio::fs::create_dir_all(&binaries_dir).await?;

    let file = tokio::fs::File::create(&temp_archive).await?;
    let mut writer = tokio::io::BufWriter::new(file);

    // Throttle progress events to avoid overwhelming the frontend
    let mut last_percentage: u8 = 0;
    let mut last_emit = std::time::Instant::now();

    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| AppError::Download(format!("Download error: {}", e)))?
    {
        writer.write_all(&chunk).await?;

        bytes_downloaded += chunk.len() as u64;

        // Calculate progress
        let percentage = if total_bytes > 0 {
            ((bytes_downloaded as f64 / total_bytes as f64) * 100.0) as u8
        } else {
            0
        };

        // Emit progress event only if percentage changed and at least 100ms elapsed
        if percentage != last_percentage && last_emit.elapsed().as_millis() >= 100 {
            last_percentage = percentage;
            last_emit = std::time::Instant::now();

            if let Err(e) = app.emit(
                "php-download-progress",
                DownloadProgress {
                    version: version.to_string(),
                    bytes_downloaded,
                    total_bytes,
                    percentage,
                },
            ) {
                debug!("[PHP Download] Failed to emit progress event: {}", e);
            }
        }
    }

    // Always emit final 100% progress
    let _ = app.emit(
        "php-download-progress",
        DownloadProgress {
            version: version.to_string(),
            bytes_downloaded: total_bytes,
            total_bytes,
            percentage: 100,
        },
    );

    // Flush and close the file
    writer.flush().await?;
    drop(writer);
    info!("[PHP Download] Download complete, extracting...");

    // Extract archive (CPU-intensive, use spawn_blocking)
    let archive = temp_archive.clone();
    let dest = binaries_dir.clone();
    tokio::task::spawn_blocking(move || extract_archive(&archive, &dest))
        .await
        .map_err(|e| AppError::Download(format!("Task join error: {}", e)))??;
    info!("[PHP Download] Extraction complete");

    // Clean up temp file
    let _ = tokio::fs::remove_file(&temp_archive).await;

    // Verify extraction succeeded
    debug!("[PHP Download] Checking for binary at: {}", sapi_path.display());
    if !sapi_path.exists() {
        // List what files were actually created for debugging
        if let Ok(entries) = std::fs::read_dir(&binaries_dir) {
            let files: Vec<_> = entries
                .filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().to_string())
                .collect();
            error!("[PHP Download] Files in binaries dir: {:?}", files);
        }
        return Err(AppError::Download(format!(
            "Extraction failed: PHP binary not created at {}",
            sapi_path.display()
        )));
    }

    // Register in database
    info!("[PHP Download] Registering PHP {} in database...", version);
    db::register_php_version(pool, version).await?;

    // Emit completion event
    let _ = app.emit("php-download-complete", version);

    info!("[PHP Download] PHP {} installed successfully", version);

    Ok(())
}

/// Returns the installed patch version for a PHP version (e.g., "8.4.17").
/// Executes `php -v` on the CLI binary to get the exact version.
pub async fn get_installed_patch_version(version: &str) -> Option<String> {
    let php_cli = paths::php_binary_path(version, "cli").ok()?;

    if !php_cli.exists() {
        return None;
    }

    // Use spawn_blocking since std::process::Command is blocking
    let result = tokio::task::spawn_blocking(move || {
        let output = std::process::Command::new(&php_cli)
            .arg("-v")
            .output()
            .ok()?;

        if !output.status.success() {
            return None;
        }

        // Parse "PHP 8.4.17 (cli) ..." to extract "8.4.17"
        let stdout = String::from_utf8_lossy(&output.stdout);
        let first_line = stdout.lines().next()?;

        // Expected format: "PHP X.Y.Z ..."
        first_line
            .strip_prefix("PHP ")?
            .split_whitespace()
            .next()
            .map(|s| s.to_string())
    })
    .await
    .ok()?;

    result
}

/// Removes PHP binaries only (not the database entry or config).
/// Used by update to remove old binaries before downloading new ones.
pub async fn remove_php_binaries(version: &str) -> Result<()> {
    info!("[PHP Remove] Removing PHP {} binaries...", version);

    #[cfg(windows)]
    {
        // Windows: remove entire version directory (php84/, php85/, etc.)
        // This removes all DLLs, extensions, and binaries in one operation
        let version_dir = paths::php_version_dir(version)?;
        if tokio::fs::try_exists(&version_dir).await.unwrap_or(false) {
            tokio::fs::remove_dir_all(&version_dir).await?;
        }
    }

    #[cfg(not(windows))]
    {
        // Unix: remove individual files (flat structure)
        for binary_type in [paths::php_sapi_type(), "cli"] {
            let path = paths::php_binary_path(version, binary_type)?;
            if tokio::fs::try_exists(&path).await.unwrap_or(false) {
                tokio::fs::remove_file(&path).await?;
            }
        }

        // Remove extensions directory
        let ext_dir = paths::extensions_dir(version)?;
        if tokio::fs::try_exists(&ext_dir).await.unwrap_or(false) {
            tokio::fs::remove_dir_all(&ext_dir).await?;
        }
    }

    info!("[PHP Remove] PHP {} binaries removed", version);

    Ok(())
}

/// Removes a PHP version.
pub async fn remove_php_internal(pool: &SqlitePool, version: &str) -> Result<()> {
    info!("[PHP Remove] Removing PHP {}...", version);

    // Check if installed
    if !db::is_php_version_installed(pool, version).await? {
        return Err(AppError::PhpNotFound(format!(
            "PHP {} is not installed",
            version
        )));
    }

    // Remove binaries
    remove_php_binaries(version).await?;

    // Remove from database
    db::unregister_php_version(pool, version).await?;

    info!("[PHP Remove] PHP {} removed successfully", version);

    Ok(())
}

