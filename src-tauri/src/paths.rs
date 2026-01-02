use crate::error::{AppError, Result};
use std::path::PathBuf;

const APP_NAME: &str = "Fadogen";

/// Converts version "8.4" to short form "84".
pub fn version_short(version: &str) -> String {
    version.replace('.', "")
}

/// Returns the application data directory.
/// - macOS: ~/Library/Application Support/Fadogen/
/// - Linux: ~/.local/share/fadogen/
/// - Windows: %LOCALAPPDATA%\Fadogen\
pub fn app_data_dir() -> Result<PathBuf> {
    dirs::data_dir()
        .map(|p| p.join(APP_NAME))
        .ok_or_else(|| AppError::Path("Could not determine app data directory".into()))
}

/// Returns the path to the SQLite database file.
pub fn database_path() -> Result<PathBuf> {
    Ok(app_data_dir()?.join("data").join("fadogen.db"))
}

/// Returns the config directory.
/// Example: ~/Library/Application Support/Fadogen/config/
pub fn config_dir() -> Result<PathBuf> {
    Ok(app_data_dir()?.join("config"))
}

/// Returns the PHP config directory for a specific version.
/// Example: ~/Library/Application Support/Fadogen/config/php/84/
pub fn php_config_dir(version: &str) -> Result<PathBuf> {
    Ok(config_dir()?.join("php").join(version_short(version)))
}

/// Returns the sockets directory.
/// Example: ~/Library/Application Support/Fadogen/sockets/
pub fn sockets_dir() -> Result<PathBuf> {
    Ok(app_data_dir()?.join("sockets"))
}

/// Returns the PHP-FPM socket path for a specific version.
/// Example: ~/Library/Application Support/Fadogen/sockets/php-fpm-84.sock
pub fn php_socket_path(version: &str) -> Result<PathBuf> {
    Ok(sockets_dir()?.join(format!("php-fpm-{}.sock", version_short(version))))
}

/// Returns the Caddy config directory.
/// Example: ~/Library/Application Support/Fadogen/config/caddy/
pub fn caddy_config_dir() -> Result<PathBuf> {
    Ok(config_dir()?.join("caddy"))
}

/// Returns the Caddy projects directory (for per-project Caddyfiles).
/// Example: ~/Library/Application Support/Fadogen/config/caddy/projects/
pub fn caddy_projects_dir() -> Result<PathBuf> {
    Ok(caddy_config_dir()?.join("projects"))
}

/// Returns the main Caddyfile path.
/// Example: ~/Library/Application Support/Fadogen/config/caddy/Caddyfile
pub fn caddyfile_path() -> Result<PathBuf> {
    Ok(caddy_config_dir()?.join("Caddyfile"))
}

/// Ensures all required directories exist.
pub fn ensure_dirs() -> Result<()> {
    let dirs = [
        app_data_dir()?.join("data"),
        config_dir()?,
        sockets_dir()?,
        caddy_config_dir()?,
        caddy_projects_dir()?,
    ];

    for dir in dirs {
        std::fs::create_dir_all(&dir)?;
    }
    Ok(())
}
