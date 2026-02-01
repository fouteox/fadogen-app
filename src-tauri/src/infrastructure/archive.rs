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

/// Extracts the archive extension from a filename.
/// Handles compound extensions like `.tar.gz` and `.tar.xz`.
pub fn archive_extension_from_filename(filename: &str) -> &str {
    if filename.ends_with(".tar.gz") {
        "tar.gz"
    } else if filename.ends_with(".tar.xz") {
        "tar.xz"
    } else {
        std::path::Path::new(filename)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("tar.gz")
    }
}

/// Extracts an archive to `dest_dir/dest_name`.
///
/// If `has_root_dir` is true, expects a single root directory in the archive
/// and renames it to `dest_name`. If false, extracts directly to `dest_name`.
///
/// Supports tar.gz and zip formats (auto-detected by extension).
/// Returns the path to the extracted directory.
pub fn extract_archive(
    archive_path: &Path,
    dest_dir: &Path,
    dest_name: &str,
    has_root_dir: bool,
) -> Result<PathBuf> {
    let extension = archive_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");

    if extension == "zip" {
        extract_zip(archive_path, dest_dir, dest_name, has_root_dir)
    } else {
        extract_tar_gz(archive_path, dest_dir, dest_name, has_root_dir)
    }
}

/// Extracts an archive expecting a single root folder (legacy wrapper).
pub fn extract_with_root(
    archive_path: &Path,
    dest_dir: &Path,
    dest_name: &str,
) -> Result<PathBuf> {
    extract_archive(archive_path, dest_dir, dest_name, true)
}

/// Extracts a tar.gz archive.
fn extract_tar_gz(
    archive_path: &Path,
    dest_dir: &Path,
    dest_name: &str,
    has_root_dir: bool,
) -> Result<PathBuf> {
    use flate2::read::GzDecoder;
    use tar::Archive;

    let target_dir = dest_dir.join(dest_name);

    if target_dir.exists() {
        std::fs::remove_dir_all(&target_dir)?;
    }

    let file = File::open(archive_path)?;
    let decoder = GzDecoder::new(file);
    let mut archive = Archive::new(decoder);

    if has_root_dir {
        // Extract to temp, find root, rename
        let temp_dir = dest_dir.join(format!("{}-extracting", dest_name));
        if temp_dir.exists() {
            std::fs::remove_dir_all(&temp_dir)?;
        }
        std::fs::create_dir_all(&temp_dir)?;

        archive.unpack(&temp_dir)?;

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
        std::fs::rename(&extracted_dir, &target_dir)?;
        std::fs::remove_dir_all(&temp_dir)?;
    } else {
        // Extract directly to target
        std::fs::create_dir_all(&target_dir)?;
        archive.unpack(&target_dir)?;
    }

    Ok(target_dir)
}

/// Extracts a zip archive.
fn extract_zip(
    archive_path: &Path,
    dest_dir: &Path,
    dest_name: &str,
    has_root_dir: bool,
) -> Result<PathBuf> {
    let target_dir = dest_dir.join(dest_name);

    if target_dir.exists() {
        std::fs::remove_dir_all(&target_dir)?;
    }

    let file = File::open(archive_path)?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|e| AppError::Download(format!("Failed to open zip: {}", e)))?;

    if has_root_dir {
        // Extract to temp, find root, rename
        let temp_dir = dest_dir.join(format!("{}-extracting", dest_name));
        if temp_dir.exists() {
            std::fs::remove_dir_all(&temp_dir)?;
        }
        std::fs::create_dir_all(&temp_dir)?;

        archive
            .extract(&temp_dir)
            .map_err(|e| AppError::Download(format!("Failed to extract zip: {}", e)))?;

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
        std::fs::rename(&extracted_dir, &target_dir)?;
        std::fs::remove_dir_all(&temp_dir)?;
    } else {
        // Extract directly to target
        std::fs::create_dir_all(&target_dir)?;
        archive
            .extract(&target_dir)
            .map_err(|e| AppError::Download(format!("Failed to extract zip: {}", e)))?;
    }

    Ok(target_dir)
}
