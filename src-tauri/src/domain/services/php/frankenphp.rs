//! The FrankenPHP of a native PHP version, installed on demand (ADR 0028).
//!
//! binaries.fadogen.app publishes one FrankenPHP per PHP branch and target,
//! built from the plan of its PHP: same version and extensions, on a
//! thread-safe PHP. Only a native Octane project needs it, so a PHP version
//! installs it the first time one asks, into `frankenphp/` inside the
//! version's directory. On macOS and Linux that is the binary, its
//! thread-safe Xdebug, and the license texts of PHP, of every library linked
//! into it, of Go and of every Go module. On Windows it is `frankenphp.exe`
//! beside the thread-safe PHP of windows.php.net it links: that PHP's DLLs,
//! its `ext` directory and the same license texts. It goes with its version:
//! removed with it, and refreshed when the version is updated.

use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::domain::services::error::{Result, ServiceError};
use crate::infra::paths;
use crate::shared::event_emitter::EventEmitter;

/// Service id of the download events.
const SERVICE_ID: &str = "frankenphp";

/// The binary at the root of the archive and of the installed directory.
const BINARY: &str = if cfg!(windows) {
    "frankenphp.exe"
} else {
    "frankenphp"
};

/// The directory of the installed FrankenPHP that holds its shared
/// extensions: `ext` in the PHP tree of Windows, `extensions` elsewhere.
const EXTENSIONS: &str = if cfg!(windows) { "ext" } else { "extensions" };

/// File of the installed directory that holds the SHA-256 of the archive it
/// was extracted from, written before the directory takes its place.
const ARCHIVE_MARKER: &str = ".archive-sha256";

/// The catalogue record of the FrankenPHP of a PHP branch.
#[derive(Debug, Clone, Deserialize)]
pub struct FrankenphpRelease {
    /// The PHP version FrankenPHP embeds, that of the PHP package it pairs with.
    pub latest: String,
    pub filename: String,
    pub sha256: String,
    /// The FrankenPHP release.
    pub frankenphp: String,
}

/// Path of the FrankenPHP of an installed PHP version, installed on demand.
pub fn binary_path(version: &str) -> Result<PathBuf> {
    Ok(paths::frankenphp_dir(version)?.join(BINARY))
}

/// Whether the FrankenPHP of a PHP version is installed.
pub fn is_installed(version: &str) -> bool {
    binary_path(version).is_ok_and(|path| path.is_file())
}

/// The directory of an installed FrankenPHP's shared extensions, which the
/// Caddyfile of a native Octane server gives its PHP as `extension_dir`.
pub fn extension_dir(frankenphp_dir: &Path) -> PathBuf {
    frankenphp_dir.join(EXTENSIONS)
}

/// Makes the FrankenPHP of an installed PHP version present and returns its
/// path. An installed one is returned as it is, without any request, so a
/// native Octane server starts offline once its FrankenPHP is there.
/// Otherwise it is read from the catalogue of the platform, downloaded,
/// checked against the SHA-256 of the catalogue before anything runs it, and
/// extracted beside the version.
pub async fn ensure(emitter: &EventEmitter, version: &str) -> Result<PathBuf> {
    ensure_in(
        &Source::published(),
        emitter,
        version,
        &paths::php_version_dir(version)?,
    )
    .await
}

/// Puts the FrankenPHP the catalogue pairs with an installed PHP version in
/// place of the installed one, when they differ: the update of the version.
/// An install that matches the catalogue is left as is, and a failed refresh
/// keeps the installed one.
pub async fn refresh(emitter: &EventEmitter, version: &str) -> Result<PathBuf> {
    refresh_in(
        &Source::published(),
        emitter,
        version,
        &paths::php_version_dir(version)?,
    )
    .await
}

/// Where the catalogue and the archives are read from.
struct Source<'a> {
    base_url: &'a str,
    platform: &'a str,
    arch: &'a str,
}

impl Source<'_> {
    fn catalogue_url(&self) -> String {
        format!(
            "{}/metadata-frankenphp-{}-{}.json",
            self.base_url, self.platform, self.arch
        )
    }

    async fn release(&self, version: &str) -> Result<FrankenphpRelease> {
        let catalogue: std::collections::HashMap<String, FrankenphpRelease> =
            crate::infra::fetch_json(&self.catalogue_url(), crate::infra::DOWNLOAD_TIMEOUT)
                .await
                .map_err(|e| download_failed(version, e))?;
        catalogue
            .get(version)
            .cloned()
            .ok_or_else(|| download_failed(version, "the catalogue publishes none for this branch"))
    }
}

impl Source<'static> {
    /// binaries.fadogen.app, for the platform the app runs on.
    fn published() -> Self {
        Source {
            base_url: crate::infra::BINARIES_BASE_URL,
            platform: paths::platform_name(),
            arch: paths::arch_name(),
        }
    }
}

/// The release the catalogue of this platform pairs with a PHP branch, for a
/// bench that fetches it without installing the version.
#[cfg(test)]
pub(crate) async fn published_release(version: &str) -> Result<FrankenphpRelease> {
    Source::published().release(version).await
}

fn download_failed(version: &str, detail: impl std::fmt::Display) -> ServiceError {
    ServiceError::FrankenphpDownloadFailed {
        version: version.to_string(),
        detail: detail.to_string(),
    }
}

/// Serializes installs: two Octane projects of one version may ask at once.
static INSTALL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// [`ensure`] against `source`, for the PHP version installed in `version_dir`.
async fn ensure_in(
    source: &Source<'_>,
    emitter: &EventEmitter,
    version: &str,
    version_dir: &Path,
) -> Result<PathBuf> {
    require_version(version, version_dir)?;
    let _install = INSTALL.lock().await;
    let directory = version_dir.join("frankenphp");
    let binary = directory.join(BINARY);
    // The marker is written before the directory takes its place: with it,
    // the install is complete.
    if installed_archive(&directory).is_some() && binary.is_file() {
        return Ok(binary);
    }
    install_release(source, emitter, version, version_dir).await
}

/// [`refresh`] against `source`, for the PHP version installed in `version_dir`.
async fn refresh_in(
    source: &Source<'_>,
    emitter: &EventEmitter,
    version: &str,
    version_dir: &Path,
) -> Result<PathBuf> {
    require_version(version, version_dir)?;
    let _install = INSTALL.lock().await;
    install_release(source, emitter, version, version_dir).await
}

fn require_version(version: &str, version_dir: &Path) -> Result<()> {
    if version_dir.is_dir() {
        Ok(())
    } else {
        Err(ServiceError::VersionNotFound {
            service: super::model::DISPLAY_NAME,
            version: version.to_string(),
        })
    }
}

/// Installs the FrankenPHP the catalogue pairs with the version, unless the
/// installed one came from the same archive. Run under [`INSTALL`].
async fn install_release(
    source: &Source<'_>,
    emitter: &EventEmitter,
    version: &str,
    version_dir: &Path,
) -> Result<PathBuf> {
    let directory = version_dir.join("frankenphp");
    let binary = directory.join(BINARY);
    let release = source.release(version).await?;
    if installed_archive(&directory).as_deref() == Some(release.sha256.as_str()) && binary.is_file()
    {
        return Ok(binary);
    }
    install(source, emitter, version, version_dir, &release).await?;
    log::info!(
        "[FrankenPHP] Installed FrankenPHP {} for PHP {}",
        release.frankenphp,
        release.latest
    );
    Ok(binary)
}

/// The SHA-256 of the archive an installed FrankenPHP came from.
fn installed_archive(directory: &Path) -> Option<String> {
    std::fs::read_to_string(directory.join(ARCHIVE_MARKER))
        .ok()
        .map(|digest| digest.trim().to_string())
}

/// Downloads `release`, checks it, and puts it in place of any installed
/// FrankenPHP of the version. Nothing of a failed install stays behind.
async fn install(
    source: &Source<'_>,
    emitter: &EventEmitter,
    version: &str,
    version_dir: &Path,
    release: &FrankenphpRelease,
) -> Result<()> {
    let archive = version_dir.join(if cfg!(windows) {
        "frankenphp-downloading.zip"
    } else {
        "frankenphp-downloading.tar.gz"
    });
    let staging = version_dir.join("frankenphp-installing");
    let result = async {
        crate::infra::download::download_with_events(
            emitter,
            SERVICE_ID,
            &format!("{}/{}", source.base_url, release.filename),
            &archive,
            Some(&release.latest),
            crate::infra::DOWNLOAD_TIMEOUT,
        )
        .await
        .map_err(|e| download_failed(version, e))?;
        if crate::infra::download::sha256_file(&archive).await? != release.sha256 {
            return Err(ServiceError::FrankenphpDigestMismatch {
                version: version.to_string(),
            });
        }
        let (archive, staging, directory) = (
            archive.clone(),
            staging.clone(),
            version_dir.join("frankenphp"),
        );
        let digest = release.sha256.clone();
        tokio::task::spawn_blocking(move || -> Result<()> {
            remove_dir_if_present(&staging)?;
            extract(&archive, &staging)?;
            std::fs::write(staging.join(ARCHIVE_MARKER), digest)?;
            put_in_place(&staging, &directory)
        })
        .await
        .map_err(|e| download_failed(version, format!("Task join error: {e}")))?
    }
    .await;
    let _ = tokio::fs::remove_file(&archive).await;
    if result.is_err() {
        let _ = tokio::fs::remove_dir_all(&staging).await;
    }
    result
}

fn remove_dir_if_present(directory: &Path) -> std::io::Result<()> {
    match std::fs::remove_dir_all(directory) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Puts the extracted `staging` in place of the installed FrankenPHP
/// `directory`. Windows refuses to delete the files of a FrankenPHP that
/// runs, a native Octane server's, while it renames their directory: the
/// installed one goes aside, whole, until nothing runs from it, as the tree
/// of an updated PHP does. Elsewhere a running program keeps the files it
/// opened, and the installed directory is removed first.
fn put_in_place(staging: &Path, directory: &Path) -> Result<()> {
    if cfg!(windows) {
        super::download::replace_tree(staging, directory)?;
        super::download::remove_replaced_trees(directory);
    } else {
        remove_dir_if_present(directory)?;
        std::fs::rename(staging, directory)?;
    }
    Ok(())
}

/// Extracts a FrankenPHP package into `directory`, the zip of Windows or the
/// tar.gz of the other platforms.
fn extract(archive: &Path, directory: &Path) -> Result<()> {
    if cfg!(windows) {
        extract_zip(archive, directory)
    } else {
        extract_tar_gz(archive, directory)
    }
}

/// Extracts the Windows package into `directory` whole: `frankenphp.exe`
/// runs beside the PHP tree it links, whose DLLs it loads from its own
/// directory. An entry that would leave `directory` is refused.
fn extract_zip(archive: &Path, directory: &Path) -> Result<()> {
    std::fs::create_dir_all(directory)?;
    zip::ZipArchive::new(std::fs::File::open(archive)?)
        .and_then(|mut zip| zip.extract(directory))
        .map_err(std::io::Error::other)?;
    require_binary(directory)
}

/// Fails unless the extracted package holds its binary at its root.
fn require_binary(directory: &Path) -> Result<()> {
    if directory.join(BINARY).is_file() {
        Ok(())
    } else {
        Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("the FrankenPHP package holds no {BINARY}"),
        )
        .into())
    }
}

/// Extracts the package of macOS and Linux into `directory`: the binary, the
/// shared extensions and the `license/` directory, nothing else.
fn extract_tar_gz(archive: &Path, directory: &Path) -> Result<()> {
    use flate2::read::GzDecoder;

    std::fs::create_dir_all(directory)?;
    let mut tar = tar::Archive::new(GzDecoder::new(std::fs::File::open(archive)?));
    for entry in tar.entries()? {
        let mut entry = entry?;
        let path = entry.path()?.into_owned();
        let entry_type = entry.header().entry_type();
        let destination = if let Some(relative) = super::download::license_entry(&path) {
            // Notices are plain text: a link here could point anywhere.
            if !(entry_type.is_file() || entry_type.is_dir()) {
                continue;
            }
            directory.join(super::download::LICENSE_DIR).join(relative)
        } else if !entry_type.is_file() {
            continue;
        } else if path.file_name() == Some(std::ffi::OsStr::new(BINARY))
            && path.parent().is_some_and(is_root)
        {
            directory.join(BINARY)
        } else if let Some(name) = shared_extension(&path) {
            directory.join("extensions").join(name)
        } else {
            continue;
        };
        if entry_type.is_dir() {
            std::fs::create_dir_all(&destination)?;
            continue;
        }
        if let Some(parent) = destination.parent() {
            std::fs::create_dir_all(parent)?;
        }
        entry.unpack(&destination)?;
    }
    require_binary(directory)?;
    crate::infra::set_executable(&directory.join(BINARY))?;
    Ok(())
}

/// Whether an archive directory is the root of the package.
fn is_root(path: &Path) -> bool {
    path.components()
        .all(|component| component == std::path::Component::CurDir)
}

/// The file name of a shared extension of the package, `extensions/<name>.so`.
fn shared_extension(path: &Path) -> Option<&std::ffi::OsStr> {
    let parent = path.parent()?;
    let name = path.file_name()?;
    let under_extensions = parent.file_name() == Some(std::ffi::OsStr::new("extensions"))
        && parent.parent().is_some_and(is_root);
    (under_extensions && Path::new(name).extension() == Some(std::ffi::OsStr::new("so")))
        .then_some(name)
}

#[cfg(test)]
#[path = "frankenphp_tests.rs"]
mod tests;
