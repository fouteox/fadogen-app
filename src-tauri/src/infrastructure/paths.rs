//! Path resolution utilities (sandbox-aware).
//!
//! Uses Tauri's path resolver which respects app sandbox containers.
//! - Dev (unsigned): ~/Library/Application Support/app.spin.app/
//! - Production (sandboxed): ~/Library/Containers/app.spin.app/Data/Library/Application Support/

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

/// Returns the platform name for download URLs.
/// - "darwin" on macOS
/// - "windows" on Windows
/// - "linux" on Linux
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

/// Returns the architecture name for download URLs.
/// - "arm64" on aarch64
/// - "x86_64" on x86_64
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
    Ok(app_data_dir()?.join("data").join("spin.db"))
}

/// Returns the config directory: `<app_data>/config/`
pub fn config_dir() -> Result<PathBuf> {
    Ok(app_data_dir()?.join("config"))
}

/// Returns the PHP config directory for a specific version.
/// - Windows: `bin_dir()/php84/` (same as binaries, so CLI users find php.ini)
/// - Unix: `config_dir()/php/84/` (separate from binaries)
pub fn php_config_dir(version: &str) -> Result<PathBuf> {
    #[cfg(windows)]
    {
        // Windows: php.ini in same dir as binaries so CLI users find it automatically
        Ok(bin_dir()?.join(format!("php{}", version_short(version))))
    }
    #[cfg(not(windows))]
    {
        Ok(config_dir()?.join("php").join(version_short(version)))
    }
}

/// Returns the bin directory: `<app_data>/bin/`
/// All binaries are stored here (PHP versions, Node.js, Caddy, Bun, wrappers).
pub fn bin_dir() -> Result<PathBuf> {
    Ok(app_data_dir()?.join("bin"))
}

/// Returns the directory for a PHP version.
/// e.g., `bin_dir()/php84/`
/// Each version is isolated in its own subdirectory.
pub fn php_version_dir(version: &str) -> Result<PathBuf> {
    Ok(bin_dir()?.join(format!("php{}", version_short(version))))
}

/// Returns the path to a PHP binary.
/// All platforms: `bin_dir()/php84/php-fpm` (or php-cgi.exe on Windows)
pub fn php_binary_path(version: &str, binary_type: &str) -> Result<PathBuf> {
    Ok(php_version_dir(version)?.join(format!("php-{}{}", binary_type, exe_extension())))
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

/// Creates a symlink for the default PHP version.
/// Called when setting default version or after extracting bundled PHP.
///
/// On Unix: creates symlink `bin_dir()/php.default` -> `php{version}/php-cli`
/// On Windows: TODO - implement later (requires admin or Developer Mode).
pub fn create_default_php_symlink(version: &str) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;

        let bin = bin_dir()?;
        let version_dir = php_version_dir(version)?;
        let sapi = php_sapi_type();

        // Create php.default -> php{version}/php-cli
        let link_path = bin.join("php.default");
        let target = version_dir.join("php-cli");

        // Remove existing symlink if present
        if link_path.symlink_metadata().is_ok() {
            let _ = std::fs::remove_file(&link_path);
        }

        // Create symlink only if target exists
        if target.exists() {
            symlink(&target, &link_path).map_err(|e| {
                AppError::Path(format!(
                    "Failed to create symlink {} -> {}: {}",
                    link_path.display(),
                    target.display(),
                    e
                ))
            })?;
        }

        // Also create php-fpm/php-cgi default symlink for service management
        let sapi_link = bin.join(format!("php-{}.default", sapi));
        let sapi_target = version_dir.join(format!("php-{}", sapi));

        if sapi_link.symlink_metadata().is_ok() {
            let _ = std::fs::remove_file(&sapi_link);
        }

        if sapi_target.exists() {
            symlink(&sapi_target, &sapi_link).map_err(|e| {
                AppError::Path(format!(
                    "Failed to create symlink {} -> {}: {}",
                    sapi_link.display(),
                    sapi_target.display(),
                    e
                ))
            })?;
        }
    }

    #[cfg(windows)]
    {
        // TODO: Windows symlinks require admin privileges or Developer Mode.
        // For now, the code uses full paths via php_binary_path().
        log::debug!("[Paths] Skipping symlinks on Windows (not implemented)");
        let _ = version;
    }

    Ok(())
}

/// Creates a symlink for the default Node.js version.
/// Called when setting default version or after downloading Node.js.
///
/// On Unix: creates symlink `bin_dir()/node.default` -> `node{major}/bin/node`
/// On Windows: TODO - implement later.
pub fn create_default_node_symlink(major: &str) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;

        let bin = bin_dir()?;
        let node_bin = node_binary_path(major)?;

        let link_path = bin.join("node.default");

        // Remove existing symlink if present
        if link_path.symlink_metadata().is_ok() {
            let _ = std::fs::remove_file(&link_path);
        }

        // Create symlink only if target exists
        if node_bin.exists() {
            symlink(&node_bin, &link_path).map_err(|e| {
                AppError::Path(format!(
                    "Failed to create symlink {} -> {}: {}",
                    link_path.display(),
                    node_bin.display(),
                    e
                ))
            })?;
        }
    }

    #[cfg(windows)]
    {
        log::debug!("[Paths] Skipping symlinks on Windows (not implemented)");
        let _ = major;
    }

    Ok(())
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
/// e.g., `bin_dir()/composer.phar`
pub fn composer_phar_path() -> Result<PathBuf> {
    Ok(bin_dir()?.join("composer.phar"))
}

// ============================================================================
// NODE.JS PATHS
// ============================================================================

/// Returns the directory name for a Node.js major version.
/// e.g., "24" -> "node24" (same pattern as PHP: "8.4" -> "php84")
pub fn node_version_name(major: &str) -> String {
    format!("node{}", major)
}

/// Returns the directory for a Node.js major version.
/// e.g., `bin_dir()/node22/` (same pattern as PHP: php84)
pub fn node_version_dir(major: &str) -> Result<PathBuf> {
    Ok(bin_dir()?.join(node_version_name(major)))
}

/// Returns the path to the Node.js binary.
/// - Unix: `bin_dir()/node{major}/bin/node`
/// - Windows: `bin_dir()/node{major}/node.exe`
pub fn node_binary_path(major: &str) -> Result<PathBuf> {
    #[cfg(windows)]
    {
        Ok(node_version_dir(major)?.join("node.exe"))
    }
    #[cfg(not(windows))]
    {
        Ok(node_version_dir(major)?.join("bin").join("node"))
    }
}

/// Returns the path to npm.
/// - Unix: `bin_dir()/node{major}/bin/npm`
/// - Windows: `bin_dir()/node{major}/npm.cmd`
pub fn npm_binary_path(major: &str) -> Result<PathBuf> {
    #[cfg(windows)]
    {
        Ok(node_version_dir(major)?.join("npm.cmd"))
    }
    #[cfg(not(windows))]
    {
        Ok(node_version_dir(major)?.join("bin").join("npm"))
    }
}

/// Returns the path to npx.
/// - Unix: `bin_dir()/node{major}/bin/npx`
/// - Windows: `bin_dir()/node{major}/npx.cmd`
pub fn npx_binary_path(major: &str) -> Result<PathBuf> {
    #[cfg(windows)]
    {
        Ok(node_version_dir(major)?.join("npx.cmd"))
    }
    #[cfg(not(windows))]
    {
        Ok(node_version_dir(major)?.join("bin").join("npx"))
    }
}

// ============================================================================
// BUN PATHS
// ============================================================================

/// Returns the path to the Bun binary.
/// - Unix: `bin_dir()/bun`
/// - Windows: `bin_dir()/bun.exe`
pub fn bun_binary_path() -> Result<PathBuf> {
    #[cfg(windows)]
    {
        Ok(bin_dir()?.join("bun.exe"))
    }
    #[cfg(not(windows))]
    {
        Ok(bin_dir()?.join("bun"))
    }
}

/// Returns the Caddy config directory: `<app_data>/config/caddy/`
pub fn caddy_config_dir() -> Result<PathBuf> {
    Ok(config_dir()?.join("caddy"))
}

/// Returns Caddy's own data directory (where it stores its PKI).
/// This is separate from our app's caddy_config_dir.
/// - macOS: `~/Library/Application Support/Caddy/`
/// - Linux: `$XDG_DATA_HOME/caddy/` or `~/.local/share/caddy/`
/// - Windows: `%APPDATA%/Caddy/`
pub fn caddy_data_dir() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join("Library/Application Support/Caddy"))
    }
    #[cfg(target_os = "linux")]
    {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
            .map(|d| d.join("caddy"))
    }
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("Caddy"))
    }
}

/// Returns Caddy's intermediate CA directory.
pub fn caddy_intermediate_ca_dir() -> Option<PathBuf> {
    caddy_data_dir().map(|d| d.join("pki/authorities/local"))
}

/// Returns the Traefik config directory: `<app_data>/config/traefik/`
pub fn traefik_config_dir() -> Result<PathBuf> {
    Ok(config_dir()?.join("traefik"))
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
/// - Dev + Prod macOS/Windows: Uses bin_dir() (app_data_dir/bin/)
/// - Prod Linux: Uses /usr/lib/spin/bin/ (moved by postinst with setcap)
pub fn caddy_binary_path() -> Result<PathBuf> {
    let binary_name = caddy_binary_name();

    // Production Linux: check system install path first (postinst moves here with setcap)
    #[cfg(all(not(debug_assertions), target_os = "linux"))]
    {
        let system_path = PathBuf::from("/usr/lib/spin/bin").join(&binary_name);
        if system_path.exists() {
            return Ok(system_path);
        }
    }

    // Dev + Prod macOS/Windows: use app_data_dir/bin/
    Ok(bin_dir()?.join(binary_name))
}

// ============================================================================
// PKI PATHS
// ============================================================================

/// Returns the PKI directory: `<app_data>/pki/`
pub fn pki_dir() -> Result<PathBuf> {
    Ok(app_data_dir()?.join("pki"))
}

/// Returns the CA certificate path: `<pki_dir>/root.crt`
pub fn ca_cert_path() -> Result<PathBuf> {
    Ok(pki_dir()?.join("root.crt"))
}

/// Returns the CA private key path: `<pki_dir>/root.key`
pub fn ca_key_path() -> Result<PathBuf> {
    Ok(pki_dir()?.join("root.key"))
}

/// Returns the server certificate path: `<pki_dir>/server.crt`
pub fn server_cert_path() -> Result<PathBuf> {
    Ok(pki_dir()?.join("server.crt"))
}

/// Returns the server private key path: `<pki_dir>/server.key`
pub fn server_key_path() -> Result<PathBuf> {
    Ok(pki_dir()?.join("server.key"))
}

/// Returns the phpinfo directory: `<app_data>/phpinfo/`
pub fn phpinfo_dir() -> Result<PathBuf> {
    Ok(app_data_dir()?.join("phpinfo"))
}

/// Returns the shell scripts directory: `<app_data>/scripts/`
pub fn scripts_dir() -> Result<PathBuf> {
    Ok(app_data_dir()?.join("scripts"))
}

/// Returns the shell backups directory: `<app_data>/data/shell_backups/`
pub fn shell_backups_dir() -> Result<PathBuf> {
    Ok(app_data_dir()?.join("data").join("shell_backups"))
}

// ============================================================================
// DATASTORE PATHS (Databases & Caches)
// ============================================================================

/// Returns the shared binaries directory for datastore services.
/// - macOS: `/Users/Shared/Spin/` (shared between users, binaries compiled for this path)
/// - Linux: `bin_dir()` (binaries are fully relocatable)
/// - Windows: `bin_dir()` (binaries are fully relocatable)
pub fn shared_services_dir() -> Result<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        Ok(PathBuf::from("/Users/Shared/Spin"))
    }
    #[cfg(not(target_os = "macos"))]
    {
        bin_dir()
    }
}

/// Returns the binary directory for a service version.
/// - macOS: `/Users/Shared/Spin/{service}/{major}/`
/// - Linux/Windows: `bin_dir()/{service}/{major}/`
pub fn service_binary_dir(service_type: &str, major: &str) -> Result<PathBuf> {
    Ok(shared_services_dir()?.join(service_type).join(major))
}

/// Returns the data directory for a service version.
/// e.g., `app_data_dir()/data/mariadb/10/`
pub fn service_data_dir(service_type: &str, major: &str) -> Result<PathBuf> {
    Ok(app_data_dir()?.join("data").join(service_type).join(major))
}

/// Returns the log directory for a service version.
/// e.g., `app_data_dir()/logs/mariadb/10/`
pub fn service_log_dir(service_type: &str, major: &str) -> Result<PathBuf> {
    Ok(app_data_dir()?.join("logs").join(service_type).join(major))
}

/// Returns the socket path for MySQL/MariaDB.
/// e.g., `data_dir/mysql.sock`
pub fn mysql_socket_path(service_type: &str, major: &str) -> Result<PathBuf> {
    Ok(service_data_dir(service_type, major)?.join("mysql.sock"))
}

/// Ensures all required directories exist.
pub fn ensure_dirs() -> Result<()> {
    let dirs = [
        app_data_dir()?.join("data"),
        pids_dir()?,
        config_dir()?,
        caddy_config_dir()?,
        caddy_projects_dir()?,
        bin_dir()?,
        blobs_dir()?,
        team_blobs_dir()?,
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
