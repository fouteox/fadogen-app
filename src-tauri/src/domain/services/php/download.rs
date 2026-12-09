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
use std::ffi::OsStr;
use std::fs::File;
use std::path::{Component, Path, PathBuf};

use log::{debug, info};
use sqlx::SqlitePool;

use super::config::ensure_php_ini;
use super::model::{PhpVersionMeta, SERVICE_ID};
use super::repository as php_repo;
use crate::domain::services::error::Result;
use crate::infra::error::InfraError;
#[cfg(unix)]
use crate::infra::set_executable;
use crate::infra::{BINARIES_BASE_URL, DOWNLOAD_TIMEOUT, fetch_json, paths};

/// Directory of a Unix PHP package, kept in the installed version, that holds
/// the notices of PHP and of every library linked into it.
pub(super) const LICENSE_DIR: &str = "license";

/// Returns the PHP metadata URL for the current platform and architecture.
fn metadata_url() -> String {
    format!(
        "{}/metadata-php-{}-{}.json",
        BINARIES_BASE_URL,
        paths::platform_name(),
        paths::arch_name()
    )
}

/// [`BundledRuntime`] implementation for first-launch PHP extraction.
pub struct BundledPhp {
    pub version: String,
}

impl crate::domain::services::core::bundled::BundledRuntime for BundledPhp {
    fn label(&self) -> &'static str {
        "PHP"
    }

    fn bundled_version(&self) -> &str {
        &self.version
    }

    fn check_binary_path(&self) -> Result<std::path::PathBuf> {
        Ok(paths::php_binary_path(
            &self.version,
            paths::php_sapi_type(),
        )?)
    }

    fn archive_resource_name(&self) -> String {
        format!(
            "resources/php-{}.{}",
            self.version,
            paths::archive_extension()
        )
    }

    fn make_extract_fn(&self) -> crate::domain::services::core::bundled::ExtractFn {
        Box::new(|archive, dest| {
            extract_archive(archive, dest).map_err(|e| InfraError::Download(e.to_string()))
        })
    }

    async fn register_if_needed(&self, pool: &SqlitePool) -> Result<()> {
        if !php_repo::is_php_version_installed(pool, &self.version).await? {
            // The bundled archive carries no metadata, so the patch is unknown
            // here; it is backfilled once on first version listing. The
            // archive itself is at hand: its digest tells a later rebuild of
            // the same patch apart.
            let archive = paths::resolve_resource(&self.archive_resource_name())?;
            let digest = crate::infra::download::sha256_file(&archive).await?;
            php_repo::register_php_version(pool, &self.version, None, Some(&digest)).await?;
            php_repo::set_default_php_version(pool, &self.version).await?;
            crate::domain::services::core::markers::set_default(SERVICE_ID, &self.version)?;
        }
        ensure_php_ini(&self.version)?;
        Ok(())
    }
}

/// Extracts an archive (tar.gz or zip) to a destination directory.
pub fn extract_archive(archive_path: &Path, dest_dir: &Path) -> Result<()> {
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

/// Path of an archive entry inside the package's `license/` directory,
/// relative to it. None for an entry outside it, or one whose path does not
/// stay inside it.
pub(super) fn license_entry(path: &Path) -> Option<PathBuf> {
    let mut components = path.components().filter(|c| *c != Component::CurDir);
    if components.next()? != Component::Normal(OsStr::new(LICENSE_DIR)) {
        return None;
    }
    let mut relative = PathBuf::new();
    for component in components {
        match component {
            Component::Normal(part) => relative.push(part),
            _ => return None,
        }
    }
    Some(relative)
}

/// Extracts a tar.gz archive to a version subdirectory: the FPM and CLI
/// binaries, the extensions and the `license/` directory.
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

        let entry_type = entry.header().entry_type();
        let is_dir = entry_type.is_dir();

        // Determine the destination path within the version directory
        let dest_path = if let Some(relative) = license_entry(&path) {
            // Notices are plain text: a link here could point anywhere.
            if !(entry_type.is_file() || is_dir) {
                continue;
            }
            version_dir.join(LICENSE_DIR).join(relative)
        } else if filename == "php-fpm" || filename == "php-cli" {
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

/// Returns the installed patch version for a PHP version (e.g., "8.4.17").
pub async fn get_installed_patch_version(version: &str) -> Option<String> {
    let php_cli = paths::php_binary_path(version, "cli").ok()?;
    crate::domain::services::core::version::get_installed_patch_from_binary(
        php_cli,
        &["-v"],
        |stdout| {
            stdout
                .lines()
                .next()?
                .strip_prefix("PHP ")?
                .split_whitespace()
                .next()
                .map(|s| s.to_string())
        },
    )
    .await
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
    remove_unix_binaries(&paths::php_version_dir(version)?).await?;

    info!("[PHP Remove] PHP {} binaries removed", version);
    Ok(())
}

/// Removes what a Unix PHP package installed in `version_dir`, and the
/// FrankenPHP the version installed on demand, which goes with it. The
/// configuration stays.
#[cfg(not(windows))]
pub(super) async fn remove_unix_binaries(version_dir: &Path) -> Result<()> {
    for binary in ["php-fpm", "php-cli"] {
        let path = version_dir.join(binary);
        if tokio::fs::try_exists(&path).await.unwrap_or(false) {
            tokio::fs::remove_file(&path).await?;
        }
    }
    for dir in ["extensions", LICENSE_DIR, "frankenphp"] {
        let dir = version_dir.join(dir);
        if tokio::fs::try_exists(&dir).await.unwrap_or(false) {
            tokio::fs::remove_dir_all(&dir).await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    use flate2::Compression;
    use flate2::write::GzEncoder;

    /// Writes a tar.gz laid out as a fadogen-binaries Unix PHP package, with
    /// the given files and symbolic links.
    fn write_unix_package(path: &Path, entries: &[(&str, &[u8])], links: &[(&str, &str)]) {
        let encoder = GzEncoder::new(File::create(path).unwrap(), Compression::fast());
        let mut builder = tar::Builder::new(encoder);
        for (name, contents) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_size(contents.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            builder.append_data(&mut header, name, *contents).unwrap();
        }
        for (name, target) in links {
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(tar::EntryType::Symlink);
            header.set_size(0);
            header.set_mode(0o777);
            builder.append_link(&mut header, name, target).unwrap();
        }
        builder.into_inner().unwrap().finish().unwrap();
    }

    #[test]
    fn the_unix_package_keeps_its_license_directory() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("php-8.4.tar.gz");
        write_unix_package(
            &archive,
            &[
                ("./php-fpm", b"fpm"),
                ("./php-cli", b"cli"),
                ("./extensions/redis.so", b"so"),
                ("./license/php_0.txt", b"PHP License"),
                ("./license/lib_openssl_0.txt", b"OpenSSL notice"),
                ("./PROVENANCE.json", b"{}"),
            ],
            &[],
        );
        let dest = dir.path().join("bin");

        extract_archive(&archive, &dest).unwrap();

        let version_dir = dest.join("php84");
        assert_eq!(
            std::fs::read(version_dir.join("license/php_0.txt")).unwrap(),
            b"PHP License"
        );
        assert_eq!(
            std::fs::read(version_dir.join("license/lib_openssl_0.txt")).unwrap(),
            b"OpenSSL notice"
        );
        assert!(version_dir.join("php-fpm").is_file());
        assert!(version_dir.join("extensions/redis.so").is_file());
        assert!(!version_dir.join("PROVENANCE.json").exists());
        // FrankenPHP comes only when a native Octane project asks for it.
        assert!(!version_dir.join("frankenphp").exists());
    }

    #[test]
    fn a_link_in_the_license_directory_is_not_extracted() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("php-8.4.tar.gz");
        write_unix_package(
            &archive,
            &[
                ("./php-fpm", b"fpm"),
                ("./license/php_0.txt", b"PHP License"),
            ],
            &[("./license/elsewhere.txt", "/etc/hostname")],
        );
        let dest = dir.path().join("bin");

        extract_archive(&archive, &dest).unwrap();

        let license_dir = dest.join("php84/license");
        assert!(license_dir.join("php_0.txt").is_file());
        assert!(
            std::fs::symlink_metadata(license_dir.join("elsewhere.txt")).is_err(),
            "the link must not be created"
        );
    }

    #[test]
    fn a_license_entry_never_leaves_its_directory() {
        assert_eq!(
            license_entry(Path::new("./license/lib_icu_0.txt")),
            Some(PathBuf::from("lib_icu_0.txt"))
        );
        assert_eq!(license_entry(Path::new("license")), Some(PathBuf::new()));
        assert_eq!(license_entry(Path::new("license/../php-fpm")), None);
        assert_eq!(license_entry(Path::new("extensions/license")), None);
        assert_eq!(license_entry(Path::new("/license/php_0.txt")), None);
    }

    #[test]
    fn the_windows_package_keeps_its_license_file() {
        use std::io::Write;

        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("php-8.4.zip");
        let mut zip = zip::ZipWriter::new(File::create(&archive).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        for (name, contents) in [
            ("php-8.4.17/php-cgi.exe", b"cgi".as_slice()),
            ("php-8.4.17/license.txt", b"PHP License".as_slice()),
        ] {
            zip.start_file(name, options).unwrap();
            zip.write_all(contents).unwrap();
        }
        zip.finish().unwrap();
        let dest = dir.path().join("bin");

        extract_archive(&archive, &dest).unwrap();

        assert_eq!(
            std::fs::read(dest.join("php84/license.txt")).unwrap(),
            b"PHP License"
        );
    }
}
