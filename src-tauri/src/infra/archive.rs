//! Archive extraction utilities.

use super::error::{InfraError, Result};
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
            .unwrap_or_else(|| {
                log::warn!(
                    "[Archive] Could not determine extension for '{}', defaulting to tar.gz",
                    filename
                );
                "tar.gz"
            })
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

/// Handles the common extraction pattern: prepare target dir, extract via closure,
/// and handle root-dir renaming if needed.
fn finalize_extraction(
    dest_dir: &Path,
    dest_name: &str,
    has_root_dir: bool,
    do_extract: impl FnOnce(&Path) -> Result<()>,
) -> Result<PathBuf> {
    let target_dir = dest_dir.join(dest_name);

    if target_dir.exists() {
        std::fs::remove_dir_all(&target_dir)?;
    }

    if has_root_dir {
        let temp_dir = dest_dir.join(format!("{}-extracting", dest_name));
        if temp_dir.exists() {
            std::fs::remove_dir_all(&temp_dir)?;
        }
        std::fs::create_dir_all(&temp_dir)?;

        do_extract(&temp_dir)?;

        let entries: Vec<_> = std::fs::read_dir(&temp_dir)?
            .filter_map(|e| e.ok())
            .filter(|e| e.path().is_dir())
            .collect();

        if entries.len() != 1 {
            std::fs::remove_dir_all(&temp_dir)?;
            return Err(InfraError::Download(
                "Unexpected archive structure: expected single root directory".to_string(),
            ));
        }

        let extracted_dir = entries[0].path();
        std::fs::rename(&extracted_dir, &target_dir)?;
        std::fs::remove_dir_all(&temp_dir)?;
    } else {
        std::fs::create_dir_all(&target_dir)?;
        do_extract(&target_dir)?;
    }

    Ok(target_dir)
}

/// Extracts a tar.gz archive.
fn extract_tar_gz(
    archive_path: &Path,
    dest_dir: &Path,
    dest_name: &str,
    has_root_dir: bool,
) -> Result<PathBuf> {
    use flate2::read::GzDecoder;

    finalize_extraction(dest_dir, dest_name, has_root_dir, |extract_to| {
        let file = File::open(archive_path)?;
        let decoder = GzDecoder::new(file);
        let mut archive = tar::Archive::new(decoder);
        unpack_tar(&mut archive, extract_to)
    })
}

/// Unpacks tar entries to a destination directory.
///
/// On Unix, delegates to the optimized bulk `unpack()`.
/// On Windows, iterates entries manually to skip symlinks (which require
/// admin privileges) and ensure proper directory creation for deep paths.
fn unpack_tar<R: std::io::Read>(archive: &mut tar::Archive<R>, dest: &Path) -> Result<()> {
    #[cfg(not(windows))]
    {
        archive.unpack(dest)?;
        Ok(())
    }

    #[cfg(windows)]
    {
        for entry_result in archive.entries()? {
            let mut entry = entry_result
                .map_err(|e| InfraError::Download(format!("Failed to read tar entry: {}", e)))?;

            let entry_type = entry.header().entry_type();

            if entry_type.is_symlink() || entry_type.is_hard_link() {
                continue;
            }

            let path = entry
                .path()
                .map_err(|e| InfraError::Download(format!("Invalid tar entry path: {}", e)))?
                .into_owned();
            let dest_path = dest.join(&path);

            if entry_type.is_dir() {
                std::fs::create_dir_all(&dest_path)?;
            } else if entry_type.is_file() {
                if let Some(parent) = dest_path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                entry.unpack(&dest_path).map_err(|e| {
                    InfraError::Download(format!("Failed to extract {}: {}", path.display(), e))
                })?;
            }
        }
        Ok(())
    }
}

/// Extracts a zip archive.
fn extract_zip(
    archive_path: &Path,
    dest_dir: &Path,
    dest_name: &str,
    has_root_dir: bool,
) -> Result<PathBuf> {
    finalize_extraction(dest_dir, dest_name, has_root_dir, |extract_to| {
        let file = File::open(archive_path)?;
        let mut archive = zip::ZipArchive::new(file)
            .map_err(|e| InfraError::Download(format!("Failed to open zip: {}", e)))?;
        unpack_zip(&mut archive, extract_to)
    })
}

/// Extracts a single matching file from a tar.gz archive.
///
/// Returns the path to the extracted file.
pub fn extract_single_file_tar_gz(
    archive_path: &Path,
    dest_dir: &Path,
    name_match: impl Fn(&str) -> bool,
) -> Result<PathBuf> {
    use flate2::read::GzDecoder;

    let file = File::open(archive_path)?;
    let decoder = GzDecoder::new(file);
    let mut archive = tar::Archive::new(decoder);

    for entry in archive.entries()? {
        let mut entry = entry?;
        let path = entry.path()?;
        let filename = path
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();

        if name_match(&filename) {
            let dest_path = dest_dir.join(&filename);
            entry.unpack(&dest_path)?;
            set_executable(&dest_path)?;
            return Ok(dest_path);
        }
    }

    Err(InfraError::Download(format!(
        "No matching file found in archive {}",
        archive_path.display()
    )))
}

/// Extracts a single matching file from a zip archive.
///
/// Matches against the full entry name (may include directory prefix).
/// Returns the path to the extracted file.
pub fn extract_single_file_zip(
    archive_path: &Path,
    dest_dir: &Path,
    name_match: impl Fn(&str) -> bool,
) -> Result<PathBuf> {
    let file = File::open(archive_path)?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|e| InfraError::Download(format!("Failed to open zip: {}", e)))?;

    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| InfraError::Download(format!("Failed to read zip entry: {}", e)))?;

        let name = entry.name().to_string();
        if !name_match(&name) {
            continue;
        }

        let filename = Path::new(&name)
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or(name.clone());
        let dest_path = dest_dir.join(&filename);

        if dest_path.exists() {
            std::fs::remove_file(&dest_path)?;
        }

        let mut outfile = File::create(&dest_path)?;
        std::io::copy(&mut entry, &mut outfile)?;
        set_executable(&dest_path)?;

        return Ok(dest_path);
    }

    Err(InfraError::Download(format!(
        "No matching file found in archive {}",
        archive_path.display()
    )))
}

/// Unpacks zip entries to a destination directory.
///
/// On Unix, delegates to the optimized bulk `extract()`.
/// On Windows, iterates entries manually with `enclosed_name()` for path
/// sanitization and `std::io::copy` for robust file creation.
fn unpack_zip(archive: &mut zip::ZipArchive<File>, dest: &Path) -> Result<()> {
    #[cfg(not(windows))]
    {
        archive
            .extract(dest)
            .map_err(|e| InfraError::Download(format!("Failed to extract zip: {}", e)))?;
        Ok(())
    }

    #[cfg(windows)]
    {
        for i in 0..archive.len() {
            let mut entry = archive
                .by_index(i)
                .map_err(|e| InfraError::Download(format!("Failed to read zip entry: {}", e)))?;

            // enclosed_name() sanitizes the path (prevents directory traversal)
            let Some(relative_path) = entry.enclosed_name() else {
                continue;
            };
            let dest_path = dest.join(relative_path);

            if entry.is_dir() {
                std::fs::create_dir_all(&dest_path)?;
            } else {
                if let Some(parent) = dest_path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                let mut outfile = File::create(&dest_path).map_err(|e| {
                    InfraError::Download(format!("Failed to create {}: {}", dest_path.display(), e))
                })?;
                std::io::copy(&mut entry, &mut outfile)?;
            }
        }
        Ok(())
    }
}
