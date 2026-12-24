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

    async fn is_wanted(&self, pool: &SqlitePool) -> Result<bool> {
        let installed = php_repo::get_installed_php_versions(pool).await?;
        Ok(installed.is_empty() || installed.contains(&self.version))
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

/// The configuration of a Windows version, which Windows keeps beside the
/// binaries, see [`paths::php_settings_root`]: its archive holds none of it,
/// and an update copies it into the new tree.
const CONFIGURATION: [&str; 2] = ["php.ini", "conf.d"];

/// Directory of the FrankenPHP a version installed on demand, see
/// [`paths::frankenphp_dir`], which an update moves into the new tree.
const FRANKENPHP_DIR: &str = "frankenphp";

/// Prefix of the name a replaced tree takes beside the one that replaced it,
/// until the programs that ran from it stop: `php84.replaced-` for `php84`.
fn replaced_prefix(name: &str) -> String {
    format!("{name}.replaced-")
}

/// Extracts a Windows PHP package into `php<major><minor>` under `dest_dir`.
///
/// The package is extracted beside the version first. An installed version
/// is then renamed aside and the new tree renamed into its place, with the
/// configuration copied over and its FrankenPHP moved over. Windows renames a
/// directory whose programs run, while it refuses to delete their files: the
/// replaced tree stays aside, whole, until they stop, see
/// [`replace_tree`] and [`remove_replaced_trees`].
/// A rename that a program outside the app prevents leaves the installed
/// version whole and fails with [`InfraError::InUse`].
fn extract_zip(archive_path: &Path, dest_dir: &Path) -> Result<()> {
    let version_short = extract_version_from_filename(archive_path).ok_or_else(|| {
        InfraError::Download(format!(
            "Could not extract PHP version from filename: {}",
            archive_path.display()
        ))
    })?;
    let version_dir = dest_dir.join(format!("php{version_short}"));
    remove_replaced_trees(&version_dir);

    let staging = dest_dir.join(format!("php{version_short}.new"));
    if staging.exists() {
        std::fs::remove_dir_all(&staging)?;
    }
    std::fs::create_dir_all(&staging)?;
    let swapped = stage_zip(archive_path, &staging, &version_dir)
        .and_then(|staged| replace_tree(&staged, &version_dir));
    let _ = std::fs::remove_dir_all(&staging);
    let replaced = swapped?;

    if let Some(replaced) = replaced {
        let frankenphp = replaced.join(FRANKENPHP_DIR);
        if frankenphp.exists()
            && let Err(e) = std::fs::rename(&frankenphp, version_dir.join(FRANKENPHP_DIR))
        {
            // FrankenPHP installs on demand: a version without it fetches it
            // again when a project needs it.
            log::warn!(
                "[PHP Download] FrankenPHP of PHP {version_short} not kept across the update: {e}"
            );
        }
        remove_replaced_trees(&version_dir);
    }
    Ok(())
}

/// Extracts the package into `staging` and copies the configuration of the
/// installed `version_dir` into the extracted tree. Returns the tree: the
/// `php-*` folder of the package, or `staging` itself for a package without
/// one.
fn stage_zip(archive_path: &Path, staging: &Path, version_dir: &Path) -> Result<PathBuf> {
    let file = File::open(archive_path)?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|e| InfraError::Download(format!("Failed to open zip: {}", e)))?;
    archive
        .extract(staging)
        .map_err(|e| InfraError::Download(format!("Failed to extract zip: {}", e)))?;

    let subfolder = std::fs::read_dir(staging)?
        .filter_map(|e| e.ok())
        .find(|e| e.file_name().to_string_lossy().starts_with("php-") && e.path().is_dir());
    let staged = subfolder.map_or_else(|| staging.to_path_buf(), |sub| sub.path());

    for name in CONFIGURATION {
        let installed = version_dir.join(name);
        if installed.is_dir() {
            copy_tree(&installed, &staged.join(name))?;
        } else if installed.is_file() {
            std::fs::copy(&installed, staged.join(name))?;
        }
    }
    Ok(staged)
}

/// Copies the directory `from` and everything under it to `to`.
fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// Puts the tree `staged` in place of `installed`, which is renamed aside
/// beside it first. Returns where the installed tree went, or None when
/// nothing was installed. A failed swap leaves `installed` as it was.
pub(super) fn replace_tree(staged: &Path, installed: &Path) -> Result<Option<PathBuf>> {
    let replaced = if installed.exists() {
        let (Some(parent), Some(name)) = (installed.parent(), installed.file_name()) else {
            return Err(InfraError::Download(format!(
                "{} has no directory to be replaced in",
                installed.display()
            ))
            .into());
        };
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let replaced = parent.join(format!(
            "{}{}-{stamp}",
            replaced_prefix(&name.to_string_lossy()),
            std::process::id()
        ));
        std::fs::rename(installed, &replaced).map_err(|e| in_use(e, installed))?;
        Some(replaced)
    } else {
        None
    };
    if let Err(e) = std::fs::rename(staged, installed) {
        if let Some(replaced) = &replaced {
            std::fs::rename(replaced, installed)?;
        }
        return Err(InfraError::Io(e).into());
    }
    Ok(replaced)
}

/// The error of a rename that another program prevents, which Windows
/// reports as access denied or as a sharing violation.
fn in_use(error: std::io::Error, path: &Path) -> crate::domain::services::error::ServiceError {
    const ERROR_ACCESS_DENIED: i32 = 5;
    const ERROR_SHARING_VIOLATION: i32 = 32;
    if cfg!(windows)
        && matches!(
            error.raw_os_error(),
            Some(ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION)
        )
    {
        InfraError::InUse(path.display().to_string()).into()
    } else {
        InfraError::Io(error).into()
    }
}

/// Removes the trees the updates of `version` put aside, those of its PHP
/// and those of its FrankenPHP, once what ran from them started again on
/// the new one. A tree whose programs still run stays for the next update.
pub async fn remove_replaced_version_trees(version: &str) -> Result<()> {
    let version_dir = paths::php_version_dir(version)?;
    tokio::task::spawn_blocking(move || {
        remove_replaced_trees(&version_dir.join(FRANKENPHP_DIR));
        remove_replaced_trees(&version_dir);
    })
    .await
    .map_err(|e| InfraError::Download(format!("Replaced PHP trees not removed: {e}")))?;
    Ok(())
}

/// Removes the trees that [`replace_tree`] put aside from `installed` and
/// that no program uses. A tree a program uses stays whole until a later
/// call: Windows would delete the rest of it under that program and only
/// refuse the files it runs.
pub(super) fn remove_replaced_trees(installed: &Path) {
    let (Some(parent), Some(name)) = (installed.parent(), installed.file_name()) else {
        return;
    };
    let prefix = replaced_prefix(&name.to_string_lossy());
    let Ok(entries) = std::fs::read_dir(parent) else {
        return;
    };
    let replaced = entries
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(&prefix))
        .map(|entry| entry.path());
    for tree in replaced {
        if in_use_tree(&tree) {
            debug!(
                "[PHP Download] {} stays until its programs stop",
                tree.display()
            );
        } else if let Err(e) = std::fs::remove_dir_all(&tree) {
            debug!("[PHP Download] {} not removed: {e}", tree.display());
        }
    }
}

/// Whether a program uses a file of `tree`, which then refuses to open for
/// writing: Windows refuses it for a program or library a process runs, and
/// for a file a program opened without sharing it. The files are asked
/// rather than the process list, which names a program by the path it
/// started from and so misses the tree a rename moved it into. A tree that
/// cannot be read counts as in use.
fn in_use_tree(tree: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(tree) else {
        return true;
    };
    entries.into_iter().any(|entry| {
        let Ok(entry) = entry else {
            return true;
        };
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => in_use_tree(&entry.path()),
            Ok(kind) if kind.is_file() => std::fs::OpenOptions::new()
                .write(true)
                .open(entry.path())
                .is_err(),
            Ok(_) => false,
            Err(_) => true,
        }
    })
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
        // What an update left beside the version for a program that ran from
        // it goes with the version once that program has stopped.
        remove_replaced_version_trees(version).await?;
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

    /// Writes a zip laid out as a fadogen-binaries Windows PHP package.
    fn write_windows_package(path: &Path, entries: &[(&str, &[u8])]) {
        use std::io::Write;

        let mut zip = zip::ZipWriter::new(File::create(path).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        for (name, contents) in entries {
            zip.start_file(*name, options).unwrap();
            zip.write_all(contents).unwrap();
        }
        zip.finish().unwrap();
    }

    /// The names under `dir` that an update left beside the versions.
    fn leftovers(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains('.'))
            .collect();
        names.sort();
        names
    }

    // A tree an update left beside the version, for a program that has
    // stopped since, goes with the version.
    #[cfg(windows)]
    #[tokio::test]
    async fn removing_a_windows_version_removes_the_trees_its_updates_left() {
        if paths::app_data_dir().is_err() {
            paths::init_test_app_data_dir(tempfile::tempdir().unwrap().keep());
        }
        let version = paths::php_version_dir("9.91").unwrap();
        std::fs::create_dir_all(version.join("ext")).unwrap();
        std::fs::write(version.join("php.ini"), b"memory_limit=1G").unwrap();
        let replaced = paths::bin_dir()
            .unwrap()
            .join(format!("{}1-2", replaced_prefix("php991")));
        std::fs::create_dir_all(replaced.join("ext")).unwrap();
        std::fs::write(replaced.join("php-cgi.exe"), b"cgi 9.91.0").unwrap();

        remove_php_binaries("9.91").await.unwrap();

        assert!(!replaced.exists());
        assert!(!version.join("ext").exists());
        assert_eq!(
            std::fs::read(version.join("php.ini")).unwrap(),
            b"memory_limit=1G"
        );
    }

    #[test]
    fn a_windows_update_keeps_the_configuration_and_the_frankenphp_of_its_version() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("bin");
        let installed = dir.path().join("php-8.4.17.zip");
        write_windows_package(
            &installed,
            &[
                ("php-8.4.17/php-cgi.exe", b"cgi 8.4.17"),
                ("php-8.4.17/ext/php_gone.dll", b"gone"),
            ],
        );
        extract_archive(&installed, &dest).unwrap();
        let version = dest.join("php84");
        std::fs::write(version.join("php.ini"), b"memory_limit=1G").unwrap();
        std::fs::create_dir_all(version.join("conf.d")).unwrap();
        std::fs::write(version.join("conf.d/90-own.ini"), b"own").unwrap();
        std::fs::create_dir_all(version.join("frankenphp")).unwrap();
        std::fs::write(version.join("frankenphp/frankenphp.exe"), b"frankenphp").unwrap();

        let update = dir.path().join("php-8.4.18.zip");
        write_windows_package(
            &update,
            &[
                ("php-8.4.18/php-cgi.exe", b"cgi 8.4.18"),
                ("php-8.4.18/ext/php_new.dll", b"new"),
            ],
        );
        extract_archive(&update, &dest).unwrap();

        assert_eq!(
            std::fs::read(version.join("php-cgi.exe")).unwrap(),
            b"cgi 8.4.18"
        );
        assert!(version.join("ext/php_new.dll").exists());
        assert!(!version.join("ext/php_gone.dll").exists());
        assert_eq!(
            std::fs::read(version.join("php.ini")).unwrap(),
            b"memory_limit=1G"
        );
        assert_eq!(
            std::fs::read(version.join("conf.d/90-own.ini")).unwrap(),
            b"own"
        );
        assert_eq!(
            std::fs::read(version.join("frankenphp/frankenphp.exe")).unwrap(),
            b"frankenphp"
        );
        assert!(leftovers(&dest).is_empty(), "{:?}", leftovers(&dest));
    }

    /// A program of the system copied as the `php-cgi.exe` of a package, so
    /// that the installed version has an executable that runs.
    #[cfg(windows)]
    fn running_package(path: &Path, version: &str, cli: &[u8]) {
        let ping = std::fs::read(r"C:\Windows\System32\PING.EXE").unwrap();
        write_windows_package(
            path,
            &[
                (&format!("php-{version}/php-cgi.exe"), &ping),
                (&format!("php-{version}/php.exe"), cli),
                (&format!("php-{version}/ext/php_x.dll"), b"ext"),
            ],
        );
    }

    // Windows refuses to delete an executable that runs, which is what an
    // update has to replace there: this test only means something on Windows.
    #[cfg(windows)]
    #[test]
    fn a_running_windows_version_is_replaced_and_its_old_tree_goes_once_it_stops() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("bin");
        let installed = dir.path().join("php-8.4.17.zip");
        running_package(&installed, "8.4.17", b"cli 8.4.17");
        extract_archive(&installed, &dest).unwrap();
        let version = dest.join("php84");
        let mut running = std::process::Command::new(version.join("php-cgi.exe"))
            .args(["-n", "120", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();

        let update = dir.path().join("php-8.4.18.zip");
        running_package(&update, "8.4.18", b"cli 8.4.18");
        let updated = extract_archive(&update, &dest);
        let replaced = leftovers(&dest);
        // What the program runs from, read before it stops.
        let kept = replaced.first().map(|name| {
            let old = dest.join(name);
            (
                std::fs::read(old.join("php.exe")).ok(),
                old.join("ext/php_x.dll").exists(),
            )
        });
        running.kill().unwrap();
        running.wait().unwrap();

        updated.unwrap();
        assert_eq!(
            std::fs::read(version.join("php.exe")).unwrap(),
            b"cli 8.4.18"
        );
        assert!(version.join("ext/php_x.dll").exists());
        assert_eq!(replaced.len(), 1, "{replaced:?}");
        assert!(replaced[0].starts_with("php84.replaced-"), "{replaced:?}");
        assert_eq!(kept, Some((Some(b"cli 8.4.17".to_vec()), true)));
        remove_replaced_trees(&dest.join("php84"));
        assert!(leftovers(&dest).is_empty(), "{:?}", leftovers(&dest));
    }

    // Windows allows an open handle to deny directory renames.
    #[cfg(windows)]
    #[test]
    fn a_windows_version_held_without_delete_sharing_stays_whole() {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_READ, FILE_SHARE_WRITE,
        };

        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("bin");
        let installed = dir.path().join("php-8.4.17.zip");
        running_package(&installed, "8.4.17", b"cli 8.4.17");
        extract_archive(&installed, &dest).unwrap();
        let version = dest.join("php84");
        std::fs::write(version.join("php.ini"), b"memory_limit=1G").unwrap();
        // Open the directory itself, allowing ordinary reads and writes but
        // withholding FILE_SHARE_DELETE until the failed update is inspected.
        let held = File::options()
            .read(true)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(&version)
            .unwrap();

        let update = dir.path().join("php-8.4.18.zip");
        running_package(&update, "8.4.18", b"cli 8.4.18");
        let refused = extract_archive(&update, &dest);
        let left = leftovers(&dest);

        assert!(
            matches!(
                refused,
                Err(crate::domain::services::error::ServiceError::Infra(
                    InfraError::InUse(_)
                ))
            ),
            "{refused:?}"
        );
        assert_eq!(
            std::fs::read(version.join("php.exe")).unwrap(),
            b"cli 8.4.17"
        );
        assert!(version.join("ext/php_x.dll").exists());
        assert!(version.join("php-cgi.exe").exists());
        assert_eq!(
            std::fs::read(version.join("php.ini")).unwrap(),
            b"memory_limit=1G"
        );
        assert!(left.is_empty(), "{left:?}");

        drop(held);
        extract_archive(&update, &dest).expect("the same update succeeds after release");
        assert_eq!(
            std::fs::read(version.join("php.exe")).unwrap(),
            b"cli 8.4.18"
        );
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

    /// The launch after the developer moved to another version and removed
    /// the bundled one leaves both choices as they are.
    #[cfg(unix)]
    #[sqlx::test]
    async fn a_removed_bundled_version_does_not_come_back_at_the_next_launch(pool: SqlitePool) {
        use crate::domain::services::core::bundled::ensure_bundled_extracted;
        use crate::domain::services::core::versioned_runtime::RuntimeRepository;

        paths::init_test_app_data_dir(tempfile::tempdir().unwrap().keep());
        let base = tempfile::tempdir().unwrap().keep();
        std::fs::create_dir(base.join("resources")).unwrap();
        let archive = File::create(base.join("resources/php-9.93.tar.gz")).unwrap();
        let mut package = tar::Builder::new(flate2::write::GzEncoder::new(
            archive,
            flate2::Compression::fast(),
        ));
        for name in ["php-fpm", "php-cli"] {
            let mut header = tar::Header::new_gnu();
            header.set_size(3);
            header.set_mode(0o755);
            header.set_cksum();
            package.append_data(&mut header, name, &b"php"[..]).unwrap();
        }
        package.into_inner().unwrap().finish().unwrap();
        paths::init_test_resource_dir(base);
        let bundled = BundledPhp {
            version: "9.93".into(),
        };

        // First launch, then the developer installs 9.94, makes it the default and
        // removes 9.93.
        ensure_bundled_extracted(&bundled, &pool).await.unwrap();
        php_repo::register_php_version(&pool, "9.94", None, None)
            .await
            .unwrap();
        let service = crate::domain::services::php::service::PhpService::new(
            pool.clone(),
            Default::default(),
        );
        service.set_default_version("9.94").await.unwrap();
        service
            .remove_version("9.93", &Default::default())
            .await
            .unwrap();
        let chosen = (
            php_repo::get_installed_php_versions(&pool).await.unwrap(),
            php_repo::get_default_php_version(&pool).await.unwrap(),
        );
        assert_eq!(chosen, (vec!["9.94".to_string()], "9.94".to_string()));

        // The next launch.
        ensure_bundled_extracted(&bundled, &pool).await.unwrap();
        assert_eq!(
            (
                php_repo::get_installed_php_versions(&pool).await.unwrap(),
                php_repo::get_default_php_version(&pool).await.unwrap(),
            ),
            chosen,
            "(installed versions, default) after the next launch"
        );
    }
}
