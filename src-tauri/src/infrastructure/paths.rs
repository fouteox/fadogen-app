//! Path resolution utilities (sandbox-aware).
//!
//! Uses Tauri's path resolver which respects app sandbox containers.
//! - Dev (unsigned): ~/Library/Application Support/app.fadogen.app/
//! - Production (sandboxed): ~/Library/Containers/app.fadogen.app/Data/Library/Application Support/

use crate::error::{AppError, Result};
use std::path::PathBuf;
use std::sync::OnceLock;
use tauri::{AppHandle, Manager};

/// Global storage for the resolved app data directory.
/// Set once during app initialization using Tauri's path resolver.
static APP_DATA_DIR: OnceLock<PathBuf> = OnceLock::new();

/// Converts version "8.4" to short form "84".
pub fn version_short(version: &str) -> String {
    version.replace('.', "")
}

// ============================================================================
// PLATFORM HELPERS
// ============================================================================

/// Returns the PHP SAPI type for the current platform.
/// - Windows: "cgi" (php-cgi.exe)
/// - macOS/Linux: "fpm" (php-fpm)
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

/// Returns the executable extension for the current platform.
#[cfg(windows)]
pub fn exe_extension() -> &'static str {
    ".exe"
}
#[cfg(not(windows))]
pub fn exe_extension() -> &'static str {
    ""
}

/// Initializes the app data directory using Tauri's path resolver.
/// Must be called once during app setup.
pub fn init_app_data_dir(app: &AppHandle) -> Result<()> {
    let path = app
        .path()
        .app_data_dir()
        .map_err(|e| AppError::Path(format!("Could not determine app data directory: {}", e)))?;

    APP_DATA_DIR
        .set(path)
        .map_err(|_| AppError::Path("App data directory already initialized".into()))?;

    Ok(())
}

/// Returns the application data directory.
/// Uses Tauri's path resolver which respects sandbox containers.
pub fn app_data_dir() -> Result<PathBuf> {
    APP_DATA_DIR
        .get()
        .cloned()
        .ok_or_else(|| AppError::Path("App data directory not initialized".into()))
}

/// Returns the path to the SQLite database file.
pub fn database_path() -> Result<PathBuf> {
    Ok(app_data_dir()?.join("data").join("fadogen.db"))
}

/// Returns the config directory: `<app_data>/config/`
pub fn config_dir() -> Result<PathBuf> {
    Ok(app_data_dir()?.join("config"))
}

/// Returns the PHP config directory for a specific version.
/// - Windows: `binaries_dir()/php84/` (same as binaries, so CLI users find php.ini)
/// - Unix: `config_dir()/php/84/` (separate from binaries)
pub fn php_config_dir(version: &str) -> Result<PathBuf> {
    #[cfg(windows)]
    {
        // Windows: php.ini in same dir as binaries so CLI users find it automatically
        Ok(binaries_dir()?.join(format!("php{}", version_short(version))))
    }
    #[cfg(not(windows))]
    {
        Ok(config_dir()?.join("php").join(version_short(version)))
    }
}

/// Returns the binaries directory: `<app_data>/binaries/`
/// All PHP versions are stored here (bundled extracted + downloaded).
pub fn binaries_dir() -> Result<PathBuf> {
    Ok(app_data_dir()?.join("binaries"))
}

/// Returns the directory for a PHP version on Windows.
/// e.g., `binaries_dir()/php84/`
/// Each version is isolated to avoid DLL conflicts.
#[cfg(windows)]
pub fn php_version_dir(version: &str) -> Result<PathBuf> {
    Ok(binaries_dir()?.join(format!("php{}", version_short(version))))
}

/// Returns the path to a PHP binary.
/// - Windows: `binaries_dir()/php84/php-cgi.exe` (isolated per version)
/// - Unix: `binaries_dir()/php84-fpm`
pub fn php_binary_path(version: &str, binary_type: &str) -> Result<PathBuf> {
    #[cfg(windows)]
    {
        // Windows: each version in its own directory to avoid DLL conflicts
        Ok(php_version_dir(version)?.join(format!("php-{}{}", binary_type, exe_extension())))
    }
    #[cfg(not(windows))]
    {
        // Unix: flat structure with version prefix
        Ok(binaries_dir()?.join(format!(
            "php{}-{}{}",
            version_short(version),
            binary_type,
            exe_extension()
        )))
    }
}

/// Returns the extensions directory for a PHP version.
/// - Windows: `binaries_dir()/php84/ext/` (isolated per version)
/// - Unix: `binaries_dir()/extensions-84/`
pub fn extensions_dir(version: &str) -> Result<PathBuf> {
    #[cfg(windows)]
    {
        Ok(php_version_dir(version)?.join("ext"))
    }
    #[cfg(not(windows))]
    {
        Ok(binaries_dir()?.join(format!("extensions-{}", version_short(version))))
    }
}

/// Returns the TCP port for PHP-FPM for a specific version.
/// Schema: 9080 + version (e.g., 8.3 -> 9083, 8.4 -> 9084, 8.5 -> 9085)
pub fn php_fpm_port(version: &str) -> u16 {
    let short = version_short(version);
    9000 + short.parse::<u16>().unwrap_or(83)
}

/// Returns the PHP-FPM listen address for a specific version.
pub fn php_fpm_address(version: &str) -> String {
    format!("127.0.0.1:{}", php_fpm_port(version))
}

/// Returns the path to the Composer PHAR binary.
/// e.g., `binaries_dir()/composer.phar`
pub fn composer_phar_path() -> Result<PathBuf> {
    Ok(binaries_dir()?.join("composer.phar"))
}

/// Returns the Caddy config directory: `<app_data>/config/caddy/`
pub fn caddy_config_dir() -> Result<PathBuf> {
    Ok(config_dir()?.join("caddy"))
}

/// Returns the Caddy projects directory: `<app_data>/config/caddy/projects/`
pub fn caddy_projects_dir() -> Result<PathBuf> {
    Ok(caddy_config_dir()?.join("projects"))
}

/// Returns the main Caddyfile path: `<app_data>/config/caddy/Caddyfile`
pub fn caddyfile_path() -> Result<PathBuf> {
    Ok(caddy_config_dir()?.join("Caddyfile"))
}

/// Returns the PID files directory: `<app_data>/data/pids/`
pub fn pids_dir() -> Result<PathBuf> {
    Ok(app_data_dir()?.join("data").join("pids"))
}

/// Returns the blobs cache directory: `<app_data>/cache/blobs/`
pub fn blobs_dir() -> Result<PathBuf> {
    Ok(app_data_dir()?.join("cache").join("blobs"))
}

/// Returns the team blobs cache directory: `<app_data>/cache/blobs/teams/`
pub fn team_blobs_dir() -> Result<PathBuf> {
    Ok(blobs_dir()?.join("teams"))
}

/// Returns the path to a cached team blob: `<app_data>/cache/blobs/teams/<team_id>.json`
pub fn team_blob_path(team_id: &str) -> Result<PathBuf> {
    Ok(team_blobs_dir()?.join(format!("{}.json", team_id)))
}

/// Returns the archive extension based on platform.
#[cfg(windows)]
pub fn archive_extension() -> &'static str {
    "zip"
}
#[cfg(not(windows))]
pub fn archive_extension() -> &'static str {
    "tar.gz"
}

/// Returns the Caddy binary name for the current platform.
pub fn caddy_binary_name() -> String {
    format!("caddy{}", exe_extension())
}

/// Returns the path to the Caddy binary.
/// - Dev + Prod macOS/Windows: Uses binaries_dir() (app_data_dir/binaries/)
/// - Prod Linux: Uses /usr/lib/fadogen/bin/ (moved by postinst with setcap)
pub fn caddy_binary_path() -> Result<PathBuf> {
    let binary_name = caddy_binary_name();

    // Production Linux: check system install path first (postinst moves here with setcap)
    #[cfg(all(not(debug_assertions), target_os = "linux"))]
    {
        let system_path = PathBuf::from("/usr/lib/fadogen/bin").join(&binary_name);
        if system_path.exists() {
            return Ok(system_path);
        }
    }

    // Dev + Prod macOS/Windows: use app_data_dir/binaries/
    Ok(binaries_dir()?.join(binary_name))
}

/// Ensures all required directories exist.
pub fn ensure_dirs() -> Result<()> {
    let dirs = [
        app_data_dir()?.join("data"),
        pids_dir()?,
        config_dir()?,
        caddy_config_dir()?,
        caddy_projects_dir()?,
        binaries_dir()?,
        blobs_dir()?,
        team_blobs_dir()?,
    ];

    for dir in dirs {
        std::fs::create_dir_all(&dir)?;
    }
    Ok(())
}
