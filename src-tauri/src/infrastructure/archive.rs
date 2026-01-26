//! Archive extraction utilities.

use crate::error::{AppError, Result};
use std::fs::File;
use std::path::{Path, PathBuf};

/// Sets executable permissions on Unix systems.
#[cfg(unix)]
pub fn set_executable(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mut perms = std::fs::metadata(path)?.permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(path, perms)?;
    Ok(())
}

/// No-op on non-Unix systems.
#[cfg(not(unix))]
pub fn set_executable(_path: &Path) -> Result<()> {
    Ok(())
}

/// Extracts an archive with a single root folder, renaming it to `dest_name`.
///
/// Supports tar.gz and zip formats (auto-detected by extension).
/// Returns the path to the extracted directory.
pub fn extract_with_root(
    archive_path: &Path,
    dest_dir: &Path,
    dest_name: &str,
) -> Result<PathBuf> {
    let extension = archive_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");

    if extension == "zip" {
        extract_zip_full(archive_path, dest_dir, dest_name)
    } else {
        extract_tar_gz_full(archive_path, dest_dir, dest_name)
    }
}

/// Extracts a tar.gz archive with a single root folder.
pub fn extract_tar_gz_full(
    archive_path: &Path,
    dest_dir: &Path,
    dest_name: &str,
) -> Result<PathBuf> {
    use flate2::read::GzDecoder;
    use tar::Archive;

    let version_dir = dest_dir.join(dest_name);

    if version_dir.exists() {
        std::fs::remove_dir_all(&version_dir)?;
    }

    let file = File::open(archive_path)?;
    let decoder = GzDecoder::new(file);
    let mut archive = Archive::new(decoder);

    // Extract to a temp directory first
    let temp_dir = dest_dir.join(format!("{}-extracting", dest_name));
    if temp_dir.exists() {
        std::fs::remove_dir_all(&temp_dir)?;
    }
    std::fs::create_dir_all(&temp_dir)?;

    archive.unpack(&temp_dir)?;

    // Find the single root directory
    let entries: Vec<_> = std::fs::read_dir(&temp_dir)?
        .filter_map(|e| e.ok())
        .filter(|e| e.path().is_dir())
        .collect();

    if entries.len() != 1 {
        std::fs::remove_dir_all(&temp_dir)?;
        return Err(AppError::Download(
            "Unexpected archive structure: expected single root directory".to_string(),
        ));
    }

    let extracted_dir = entries[0].path();

    // Rename to destination name
    std::fs::rename(&extracted_dir, &version_dir)?;
    std::fs::remove_dir_all(&temp_dir)?;

    Ok(version_dir)
}

/// Extracts a zip archive with a single root folder.
pub fn extract_zip_full(
    archive_path: &Path,
    dest_dir: &Path,
    dest_name: &str,
) -> Result<PathBuf> {
    let version_dir = dest_dir.join(dest_name);

    if version_dir.exists() {
        std::fs::remove_dir_all(&version_dir)?;
    }

    let file = File::open(archive_path)?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|e| AppError::Download(format!("Failed to open zip: {}", e)))?;

    // Extract to a temp directory first
    let temp_dir = dest_dir.join(format!("{}-extracting", dest_name));
    if temp_dir.exists() {
        std::fs::remove_dir_all(&temp_dir)?;
    }
    std::fs::create_dir_all(&temp_dir)?;

    archive
        .extract(&temp_dir)
        .map_err(|e| AppError::Download(format!("Failed to extract zip: {}", e)))?;

    // Find the single root directory
    let entries: Vec<_> = std::fs::read_dir(&temp_dir)?
        .filter_map(|e| e.ok())
        .filter(|e| e.path().is_dir())
        .collect();

    if entries.len() != 1 {
        std::fs::remove_dir_all(&temp_dir)?;
        return Err(AppError::Download(
            "Unexpected archive structure: expected single root directory".to_string(),
        ));
    }

    let extracted_dir = entries[0].path();

    // Rename to destination name
    std::fs::rename(&extracted_dir, &version_dir)?;
    std::fs::remove_dir_all(&temp_dir)?;

    Ok(version_dir)
}
