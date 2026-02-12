//! Path resolution utilities (sandbox-aware).
//!
//! Uses Tauri's path resolver which respects app sandbox containers.
//! The app identifier determines all derived paths:
//! - Dev (`debug_assertions`): `app.spin.app.dev` — isolated data directory
//! - Production: `app.spin.app` — standard data directory

use crate::error::{AppError, Result};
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
        .map_err(|_| AppError::Path("App identifier already initialized".into()))?;

    APP_HANDLE
        .set(app.clone())
        .map_err(|_| AppError::Path("App handle already initialized".into()))
}

/// Returns the app identifier (e.g. `app.spin.app` in prod, `app.spin.app.dev` in dev).
pub fn app_identifier() -> Result<&'static str> {
    APP_IDENTIFIER
        .get()
        .map(|s| s.as_str())
        .ok_or_else(|| AppError::Path("App identifier not initialized".into()))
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

pub fn app_data_dir() -> Result<&'static PathBuf> {
    APP_DATA_DIR
        .get()
        .ok_or_else(|| AppError::Path("App data directory not initialized".into()))
}

/// Initializes the resource base directory.
/// In production, uses Tauri's resource_dir(). In dev, falls back to CARGO_MANIFEST_DIR.
pub fn init_resource_dir(app: &AppHandle) -> Result<()> {
    let base = app
        .path()
        .resource_dir()
        .map_err(|e| AppError::Path(format!("Cannot determine resource dir: {}", e)))?;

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
        .map_err(|_| AppError::Path("Resource base directory already initialized".into()))?;

    Ok(())
}

/// Resolves a bundled resource path.
/// `bundle_path` matches the path in tauri.conf.json (e.g. "resources/caddy", "templates/traefik.yaml").
///
/// Uses Tauri's native resolve API first, then falls back to the stored base directory.
pub fn resolve_resource(bundle_path: &str) -> Result<PathBuf> {
    // Primary: Tauri native resolve API
    if let Some(app) = APP_HANDLE.get() {
        if let Ok(path) =
            app.path()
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
    }

    // Fallback: stored base directory
    let base = RESOURCE_BASE_DIR
        .get()
        .ok_or_else(|| AppError::Path("Resource base directory not initialized".into()))?;
    let path = base.join(bundle_path);
    if path.exists() {
        Ok(path)
    } else {
        Err(AppError::Path(format!(
            "Bundled resource not found: {} (base: {})",
            bundle_path,
            base.display()
        )))
    }
}

pub fn database_path() -> Result<PathBuf> {
    Ok(app_data_dir()?.join("data").join("spin.db"))
}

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

pub fn bin_dir() -> Result<PathBuf> {
    Ok(app_data_dir()?.join("bin"))
}

pub fn php_version_dir(version: &str) -> Result<PathBuf> {
    Ok(bin_dir()?.join(format!("php{}", version_short(version))))
}

pub fn php_binary_path(version: &str, binary_type: &str) -> Result<PathBuf> {
    Ok(php_version_dir(version)?.join(format!("php-{}{}", binary_type, exe_extension())))
}

/// Creates a PHP CLI Command with PHP_INI_SCAN_DIR configured for correct php.ini loading.
pub fn php_command(version: &str) -> Result<std::process::Command> {
    let binary = php_binary_path(version, "cli")?;
    let config_dir = php_config_dir(version)?;

    let mut cmd = super::command::silent_cmd(binary);
    cmd.env("PHP_INI_SCAN_DIR", format!("{}/", config_dir.display()));

    Ok(cmd)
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

/// e.g., "24" -> "node24"
pub fn node_version_name(major: &str) -> String {
    format!("node{}", major)
}

pub fn node_version_dir(major: &str) -> Result<PathBuf> {
    Ok(bin_dir()?.join(node_version_name(major)))
}

/// Resolves a Node.js tool path within the versioned directory.
/// Unix: `node{major}/bin/{name}`, Windows: `node{major}/{name}{windows_ext}`.
fn node_tool_path(major: &str, name: &str, _windows_ext: &str) -> Result<PathBuf> {
    #[cfg(windows)]
    {
        Ok(node_version_dir(major)?.join(format!("{}{}", name, _windows_ext)))
    }
    #[cfg(not(windows))]
    {
        Ok(node_version_dir(major)?.join("bin").join(name))
    }
}

pub fn node_binary_path(major: &str) -> Result<PathBuf> {
    node_tool_path(major, "node", ".exe")
}

pub fn npm_binary_path(major: &str) -> Result<PathBuf> {
    node_tool_path(major, "npm", ".cmd")
}

pub fn npx_binary_path(major: &str) -> Result<PathBuf> {
    node_tool_path(major, "npx", ".cmd")
}

pub fn bun_binary_path() -> Result<PathBuf> {
    Ok(bin_dir()?.join(format!("bun{}", exe_extension())))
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

pub fn caddy_intermediate_ca_dir() -> Result<PathBuf> {
    Ok(caddy_data_dir()?.join("pki").join("authorities").join("local"))
}

pub fn traefik_config_dir() -> Result<PathBuf> {
    Ok(config_dir()?.join("traefik"))
}

pub fn traefik_dynamic_dir() -> Result<PathBuf> {
    Ok(traefik_config_dir()?.join("dynamic"))
}

pub fn caddy_projects_dir() -> Result<PathBuf> {
    Ok(caddy_config_dir()?.join("projects"))
}

pub fn caddyfile_path() -> Result<PathBuf> {
    Ok(caddy_config_dir()?.join("Caddyfile"))
}

pub fn pids_dir() -> Result<PathBuf> {
    Ok(app_data_dir()?.join("data").join("pids"))
}

pub fn blobs_dir() -> Result<PathBuf> {
    Ok(app_data_dir()?.join("cache").join("blobs"))
}

pub fn team_blobs_dir() -> Result<PathBuf> {
    Ok(blobs_dir()?.join("teams"))
}

pub fn team_blob_path(team_id: &str) -> Result<PathBuf> {
    Ok(team_blobs_dir()?.join(format!("{}.json", team_id)))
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
        if let Some(app) = APP_HANDLE.get() {
            if let Ok(resource_dir) = app.path().resource_dir() {
                let system_path = resource_dir.join("bin").join(&binary_name);
                if system_path.exists() {
                    return Ok(system_path);
                }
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

/// Returns the shared binaries directory for datastore services.
/// - macOS: `/Users/Shared/Fadogen/` (shared between users, binaries compiled for this path)
/// - Linux: `bin_dir()` (binaries are fully relocatable)
/// - Windows: `bin_dir()` (binaries are fully relocatable)
// TODO: Change back to /Users/Shared/Spin once binaries are recompiled with correct rpaths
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

pub fn mysql_socket_path(service_type: &str, major: &str) -> Result<PathBuf> {
    Ok(service_data_dir(service_type, major)?.join("mysql.sock"))
}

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
        traefik_dynamic_dir()?,
    ];

    for dir in dirs {
        std::fs::create_dir_all(&dir)?;
    }
    Ok(())
}
