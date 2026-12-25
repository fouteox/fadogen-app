//! Path resolution utilities (sandbox-aware).
//!
//! Uses Tauri's path resolver which respects app sandbox containers.
//! The app identifier determines all derived paths:
//! - Dev (`debug_assertions`): `app.fadogen.app.dev`, isolated data directory
//! - Production: `app.fadogen.dev`, standard data directory

use super::error::{InfraError, Result};
use std::path::PathBuf;
use std::sync::OnceLock;
use tauri::{AppHandle, Manager};

static APP_DATA_DIR: OnceLock<PathBuf> = OnceLock::new();
static RESOURCE_BASE_DIR: OnceLock<PathBuf> = OnceLock::new();
static APP_HANDLE: OnceLock<AppHandle> = OnceLock::new();
static APP_IDENTIFIER: OnceLock<String> = OnceLock::new();

/// Captures the app identifier and handle. Must be called once during setup,
/// before `init_app_data_dir` and `init_resource_dir`.
pub fn init_app_handle(app: &AppHandle) -> Result<()> {
    APP_IDENTIFIER
        .set(app.config().identifier.clone())
        .map_err(|_| InfraError::Path("App identifier already initialized".into()))?;

    APP_HANDLE
        .set(app.clone())
        .map_err(|_| InfraError::Path("App handle already initialized".into()))
}

/// Returns the app identifier (e.g. `app.fadogen.app` in prod, `app.fadogen.app.dev` in dev).
pub fn app_identifier() -> Result<&'static str> {
    APP_IDENTIFIER
        .get()
        .map(|s| s.as_str())
        .ok_or_else(|| InfraError::Path("App identifier not initialized".into()))
}

#[cfg(test)]
pub(crate) fn init_test_identifier() {
    let _ = APP_IDENTIFIER.set("test.keychain".to_string());
}

/// Points the app data directory at `path` for a test that drives the app
/// paths without a Tauri handle. The directory is set once per process.
#[cfg(test)]
pub(crate) fn init_test_app_data_dir(path: PathBuf) {
    let _ = APP_DATA_DIR.set(path);
}

/// Gives a bench that reads what Fadogen publishes an app data directory among
/// the fixtures, where the app keeps the date of each catalogue it reads. A
/// bench that set its own keeps it.
#[cfg(test)]
pub(crate) fn init_fixture_app_data_dir() {
    init_test_app_data_dir(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(".fixtures/app-data"));
}

/// Points the bundled resources at `path`, the directory that holds
/// `resources/`, for a test without a Tauri handle. Set once per process.
#[cfg(all(test, unix))]
pub(crate) fn init_test_resource_dir(path: PathBuf) {
    let _ = RESOURCE_BASE_DIR.set(path);
}

/// Converts version "8.4" to short form "84".
pub fn version_short(version: &str) -> String {
    version.replace('.', "")
}

/// Shared directory path for macOS (used by multiple services).
#[cfg(target_os = "macos")]
const SHARED_DIR_MACOS: &str = "/Users/Shared/Fadogen";

/// Platform name for download URLs.
pub fn platform_name() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "darwin"
    }
    #[cfg(target_os = "windows")]
    {
        "windows"
    }
    #[cfg(target_os = "linux")]
    {
        "linux"
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        "unknown"
    }
}

/// Architecture name for download URLs.
pub fn arch_name() -> &'static str {
    #[cfg(target_arch = "aarch64")]
    {
        "arm64"
    }
    #[cfg(not(target_arch = "aarch64"))]
    {
        "x86_64"
    }
}

/// PHP SAPI type: "cgi" on Windows, "fpm" elsewhere.
pub fn php_sapi_type() -> &'static str {
    #[cfg(windows)]
    {
        "cgi"
    }
    #[cfg(not(windows))]
    {
        "fpm"
    }
}

#[cfg(windows)]
pub fn exe_extension() -> &'static str {
    ".exe"
}
#[cfg(not(windows))]
pub fn exe_extension() -> &'static str {
    ""
}

/// Must be called once during app setup. The directory is the local one,
/// which only differs on Windows: `%LOCALAPPDATA%` rather than the roaming
/// `%APPDATA%`, since binaries and service data are machine specific.
pub fn init_app_data_dir(app: &AppHandle) -> Result<()> {
    let path = app
        .path()
        .app_local_data_dir()
        .map_err(|e| InfraError::Path(format!("Could not determine app data directory: {}", e)))?;

    APP_DATA_DIR
        .set(path)
        .map_err(|_| InfraError::Path("App data directory already initialized".into()))?;

    Ok(())
}

pub fn app_data_dir() -> Result<&'static PathBuf> {
    APP_DATA_DIR
        .get()
        .ok_or_else(|| InfraError::Path("App data directory not initialized".into()))
}

/// Initializes the resource base directory.
/// In production, uses Tauri's resource_dir(). In dev, falls back to CARGO_MANIFEST_DIR.
pub fn init_resource_dir(app: &AppHandle) -> Result<()> {
    let base = app
        .path()
        .resource_dir()
        .map_err(|e| InfraError::Path(format!("Cannot determine resource dir: {}", e)))?;

    log::info!("[Paths] Tauri resource_dir: {}", base.display());

    let base = if base.join("resources").exists() || base.join("templates").exists() {
        base
    } else if cfg!(debug_assertions) {
        let dev_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        log::debug!(
            "[Paths] Dev fallback to CARGO_MANIFEST_DIR: {}",
            dev_dir.display()
        );
        dev_dir
    } else {
        log::error!(
            "[Paths] Resource dir has no resources/ or templates/ subdirectory: {}",
            base.display()
        );
        base
    };

    RESOURCE_BASE_DIR
        .set(base)
        .map_err(|_| InfraError::Path("Resource base directory already initialized".into()))?;

    Ok(())
}

/// Resolves a bundled resource path.
/// `bundle_path` matches the path in tauri.conf.json (e.g. "resources/caddy", "resources/mailpit").
///
/// Uses Tauri's native resolve API first, then falls back to the stored base directory.
pub fn resolve_resource(bundle_path: &str) -> Result<PathBuf> {
    // Primary: Tauri native resolve API
    if let Some(app) = APP_HANDLE.get()
        && let Ok(path) = app
            .path()
            .resolve(bundle_path, tauri::path::BaseDirectory::Resource)
    {
        if path.exists() {
            return Ok(path);
        }
        if cfg!(debug_assertions) {
            log::debug!(
                "[Paths] Tauri resolve miss (dev expected): {} for bundle_path: {}",
                path.display(),
                bundle_path
            );
        } else {
            log::warn!(
                "[Paths] Tauri resolve found no file at: {} for bundle_path: {}",
                path.display(),
                bundle_path
            );
        }
    }

    // Fallback: stored base directory
    let base = RESOURCE_BASE_DIR
        .get()
        .ok_or_else(|| InfraError::Path("Resource base directory not initialized".into()))?;
    let path = base.join(bundle_path);
    if path.exists() {
        Ok(path)
    } else {
        Err(InfraError::Path(format!(
            "Bundled resource not found: {} (base: {})",
            bundle_path,
            base.display()
        )))
    }
}

pub fn database_path() -> Result<PathBuf> {
    Ok(app_data_dir()?.join("data").join("fadogen.db"))
}

pub fn config_dir() -> Result<PathBuf> {
    Ok(app_data_dir()?.join("config"))
}

/// Root directory holding the per-version PHP config directories.
/// - Windows: `bin_dir()/` (php.ini next to the binaries, so CLI users find it)
/// - Unix: `config_dir()/php/` (separate from binaries)
pub fn php_settings_root() -> Result<PathBuf> {
    #[cfg(windows)]
    {
        bin_dir()
    }
    #[cfg(not(windows))]
    {
        Ok(config_dir()?.join("php"))
    }
}

/// The PHP config directory of `version` under an explicit settings root:
/// the Container resolution injects the root (tests use a temp dir), and
/// [`php_config_dir`] derives it from the app paths, one join, no drift.
pub fn php_config_dir_in(root: &std::path::Path, version: &str) -> PathBuf {
    #[cfg(windows)]
    {
        root.join(format!("php{}", version_short(version)))
    }
    #[cfg(not(windows))]
    {
        root.join(version_short(version))
    }
}

/// Returns the PHP config directory for a specific version.
pub fn php_config_dir(version: &str) -> Result<PathBuf> {
    Ok(php_config_dir_in(&php_settings_root()?, version))
}

/// The app's binary storage under `app_data`: runtimes, tools and markers
/// the app runs by full path. It is never put on PATH, see [`shims_dir_in`].
pub fn bin_dir_in(app_data: &std::path::Path) -> PathBuf {
    app_data.join("bin")
}

pub fn bin_dir() -> Result<PathBuf> {
    Ok(bin_dir_in(app_data_dir()?))
}

pub fn php_version_dir(version: &str) -> Result<PathBuf> {
    Ok(bin_dir()?.join(format!("php{}", version_short(version))))
}

/// Directory of the FrankenPHP a PHP version installs on demand, inside the
/// version's own directory so that it goes with it.
pub fn frankenphp_dir(version: &str) -> Result<PathBuf> {
    Ok(php_version_dir(version)?.join("frankenphp"))
}

pub fn php_binary_path(version: &str, binary_type: &str) -> Result<PathBuf> {
    Ok(php_version_dir(version)?.join(format!("php-{}{}", binary_type, exe_extension())))
}

/// Creates a PHP CLI Command with the configuration environment of its version,
/// see [`php_ini_env`].
pub fn php_command(version: &str) -> Result<std::process::Command> {
    Ok(php_command_at(
        &php_binary_path(version, "cli")?,
        &php_config_dir(version)?,
    ))
}

/// The PHP CLI Command of an explicit binary and config directory: the
/// generation receives both resolved, and [`php_command`] derives them from
/// the app paths, one environment, no drift.
pub fn php_command_at(
    binary: &std::path::Path,
    config_dir: &std::path::Path,
) -> std::process::Command {
    let mut cmd = super::command::silent_cmd(binary);
    for (key, value) in php_ini_env(config_dir) {
        cmd.env(key, value);
    }
    cmd
}

/// The directory PHP scans for the additional ini files of a version whose
/// config directory is `config_dir`, see [`fadogen_shim::php_ini::scan_dir_of`].
pub fn php_scan_dir_of(config_dir: &std::path::Path) -> PathBuf {
    fadogen_shim::php_ini::scan_dir_of(config_dir)
}

/// The environment every native PHP of a version runs with, the one the
/// shim gives it too, see [`fadogen_shim::php_ini::env`].
pub fn php_ini_env(config_dir: &std::path::Path) -> Vec<(&'static str, std::ffi::OsString)> {
    fadogen_shim::php_ini::env(config_dir)
}

/// Returns the extensions directory for a PHP version.
/// - Windows: `bin_dir()/php84/ext/` (PHP Windows convention)
/// - Unix: `bin_dir()/php84/extensions/`
pub fn extensions_dir(version: &str) -> Result<PathBuf> {
    #[cfg(windows)]
    {
        Ok(php_version_dir(version)?.join("ext"))
    }
    #[cfg(not(windows))]
    {
        Ok(php_version_dir(version)?.join("extensions"))
    }
}

pub fn composer_phar_path() -> Result<PathBuf> {
    Ok(bin_dir()?.join("composer.phar"))
}

pub fn cloudflared_binary_path() -> Result<PathBuf> {
    Ok(bin_dir()?.join(format!("cloudflared{}", exe_extension())))
}

pub fn caddy_config_dir() -> Result<PathBuf> {
    Ok(config_dir()?.join("caddy"))
}

pub fn mailpit_binary_path() -> Result<PathBuf> {
    Ok(bin_dir()?.join(format!("mailpit{}", exe_extension())))
}

pub fn mailpit_data_dir() -> Result<PathBuf> {
    Ok(app_data_dir()?.join("data").join("mailpit"))
}

/// Reference copies of the Quadlet Units Fadogen deposited in the Machine, kept
/// for comparison, re-deposit and removal without reading the VM back.
pub fn units_reference_dir() -> Result<PathBuf> {
    Ok(app_data_dir()?.join("units"))
}

/// Directory of a project's native Octane server (ADR 0028): the Caddyfile
/// Fadogen renders for it, and the configuration and data directories of
/// the Caddy inside it, apart from the user's own Caddy.
pub fn native_octane_dir(project_id: &str) -> Result<PathBuf> {
    Ok(native_octane_root()?.join(project_id))
}

/// Directory holding the directory of each project's native Octane server,
/// see [`native_octane_dir`].
pub fn native_octane_root() -> Result<PathBuf> {
    Ok(app_data_dir()?.join("native-octane"))
}

/// Backups a data copy takes of the side it is about to reload, for the
/// length of one switch (ADR 0025): a failed copy reloads the target from
/// here, a successful one leaves nothing behind.
pub fn data_backup_dir() -> Result<PathBuf> {
    Ok(app_data_dir()?.join("data-backups"))
}

/// Returns the binary directory for a singleton service.
/// - macOS: `/Users/Shared/Fadogen/{service}/`
/// - Linux/Windows: `bin_dir()/{service}/`
fn singleton_binary_dir(service: &str) -> Result<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        Ok(PathBuf::from(SHARED_DIR_MACOS).join(service))
    }
    #[cfg(not(target_os = "macos"))]
    {
        Ok(bin_dir()?.join(service))
    }
}

pub fn reverb_binary_dir() -> Result<PathBuf> {
    singleton_binary_dir("reverb")
}

pub fn reverb_data_dir() -> Result<PathBuf> {
    Ok(app_data_dir()?.join("data").join("reverb"))
}

pub fn garage_binary_dir() -> Result<PathBuf> {
    singleton_binary_dir("garage")
}

pub fn garage_binary_path() -> Result<PathBuf> {
    Ok(garage_binary_dir()?.join("garage"))
}

pub fn garage_config_dir() -> Result<PathBuf> {
    Ok(config_dir()?.join("garage"))
}

pub fn garage_config_path() -> Result<PathBuf> {
    Ok(garage_config_dir()?.join("garage.toml"))
}

pub fn garage_data_dir() -> Result<PathBuf> {
    Ok(app_data_dir()?.join("data").join("garage"))
}

pub fn typesense_binary_dir() -> Result<PathBuf> {
    singleton_binary_dir("typesense")
}

pub fn typesense_binary_path() -> Result<PathBuf> {
    Ok(typesense_binary_dir()?.join("typesense-server"))
}

pub fn typesense_data_dir() -> Result<PathBuf> {
    Ok(app_data_dir()?.join("data").join("typesense"))
}

/// Caddy is configured via XDG_DATA_HOME to use app_data_dir.
pub fn caddy_data_dir() -> Result<PathBuf> {
    Ok(app_data_dir()?.join("caddy"))
}

/// The AF_UNIX socket the admin API of the Proxy local listens on, in the
/// data directory of Caddy, on every platform.
pub fn caddy_admin_socket_path() -> Result<PathBuf> {
    Ok(caddy_data_dir()?.join("admin.sock"))
}

pub fn caddy_intermediate_ca_dir() -> Result<PathBuf> {
    Ok(caddy_data_dir()?
        .join("pki")
        .join("authorities")
        .join("local"))
}

pub fn caddy_projects_dir() -> Result<PathBuf> {
    Ok(caddy_config_dir()?.join("projects"))
}

pub fn caddyfile_path() -> Result<PathBuf> {
    Ok(caddy_config_dir()?.join("Caddyfile"))
}

/// Where the date of the last catalogue read is kept, a file for each.
pub fn accepted_catalogues_dir() -> Result<PathBuf> {
    Ok(app_data_dir()?.join("data").join("catalogues"))
}

pub fn pids_dir() -> Result<PathBuf> {
    Ok(app_data_dir()?.join("data").join("pids"))
}

#[cfg(windows)]
pub fn archive_extension() -> &'static str {
    "zip"
}
#[cfg(not(windows))]
pub fn archive_extension() -> &'static str {
    "tar.gz"
}

pub fn caddy_binary_name() -> String {
    format!("caddy{}", exe_extension())
}

/// Returns the Caddy binary path.
/// Production Linux checks `resource_dir/bin/` first (setcap applied by postinst).
pub fn caddy_binary_path() -> Result<PathBuf> {
    let binary_name = caddy_binary_name();

    // Production Linux: derive path from Tauri's resource_dir (respects productName casing)
    #[cfg(all(not(debug_assertions), target_os = "linux"))]
    {
        if let Some(app) = APP_HANDLE.get()
            && let Ok(resource_dir) = app.path().resource_dir()
        {
            let system_path = resource_dir.join("bin").join(&binary_name);
            if system_path.exists() {
                return Ok(system_path);
            }
        }
    }

    // Dev + Prod macOS/Windows: use app_data_dir/bin/
    Ok(bin_dir()?.join(binary_name))
}

pub fn pki_dir() -> Result<PathBuf> {
    Ok(app_data_dir()?.join("pki"))
}

pub fn ca_cert_path() -> Result<PathBuf> {
    Ok(pki_dir()?.join("root.crt"))
}

pub fn ca_key_path() -> Result<PathBuf> {
    Ok(pki_dir()?.join("root.key"))
}

pub fn server_cert_path() -> Result<PathBuf> {
    Ok(pki_dir()?.join("server.crt"))
}

pub fn server_key_path() -> Result<PathBuf> {
    Ok(pki_dir()?.join("server.key"))
}

pub fn phpinfo_dir() -> Result<PathBuf> {
    Ok(app_data_dir()?.join("phpinfo"))
}

pub fn scripts_dir() -> Result<PathBuf> {
    Ok(app_data_dir()?.join("scripts"))
}

pub fn shell_backups_dir() -> Result<PathBuf> {
    Ok(app_data_dir()?.join("data").join("shell_backups"))
}

/// The directory the shell integration puts first on PATH under `app_data`.
/// It holds only the `php` shim and the composer wrapper, so no binary of
/// the storage, `caddy` or `cloudflared` for one, shadows the user's own.
/// The shim, by `detect_bin_dir` in `fadogen-shim`, and the composer
/// wrappers of `domain::shell` reach the storage from it as `../../bin`.
pub fn shims_dir_in(app_data: &std::path::Path) -> PathBuf {
    app_data.join("shell").join("bin")
}

pub fn shims_dir() -> Result<PathBuf> {
    Ok(shims_dir_in(app_data_dir()?))
}

/// The index of the projects and their mode, which the shim reads beside
/// `shims_dir()`.
pub fn project_index() -> Result<PathBuf> {
    Ok(app_data_dir()?
        .join("shell")
        .join(fadogen_shim::projects::INDEX_FILE))
}

/// The POSIX script the shell startup files source to put `shims_dir()` on
/// PATH. Outside `shims_dir()`, where a file named `env` would shadow
/// `/usr/bin/env`.
#[cfg(unix)]
pub fn shell_env_script() -> Result<PathBuf> {
    Ok(app_data_dir()?.join("shell").join("env"))
}

/// Returns the shared binaries directory for datastore services.
/// - macOS: `/Users/Shared/Fadogen/` (shared between users, binaries compiled for this path)
/// - Linux: `bin_dir()` (binaries are fully relocatable)
/// - Windows: `bin_dir()` (binaries are fully relocatable)
pub fn shared_services_dir() -> Result<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        Ok(PathBuf::from(SHARED_DIR_MACOS))
    }
    #[cfg(not(target_os = "macos"))]
    {
        bin_dir()
    }
}

pub fn service_binary_dir(service_type: &str, major: &str) -> Result<PathBuf> {
    Ok(shared_services_dir()?.join(service_type).join(major))
}

pub fn service_data_dir(service_type: &str, major: &str) -> Result<PathBuf> {
    Ok(app_data_dir()?.join("data").join(service_type).join(major))
}

pub fn service_log_dir(service_type: &str, major: &str) -> Result<PathBuf> {
    Ok(app_data_dir()?.join("logs").join(service_type).join(major))
}

pub fn ensure_dirs() -> Result<()> {
    let dirs = [
        app_data_dir()?.join("data"),
        pids_dir()?,
        config_dir()?,
        caddy_config_dir()?,
        caddy_projects_dir()?,
        bin_dir()?,
        pki_dir()?,
        phpinfo_dir()?,
        shared_services_dir()?,
        scripts_dir()?,
        shell_backups_dir()?,
    ];

    for dir in dirs {
        std::fs::create_dir_all(&dir)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_admin_socket_lives_in_the_caddy_data_directory() {
        init_test_app_data_dir(tempfile::TempDir::new().unwrap().keep());

        let socket = caddy_admin_socket_path().unwrap();

        assert_eq!(socket.parent(), Some(caddy_data_dir().unwrap().as_path()));
        assert_eq!(socket.file_name(), Some("admin.sock".as_ref()));
    }
}
