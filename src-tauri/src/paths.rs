use crate::error::{AppError, Result};
use std::path::PathBuf;

const APP_NAME: &str = "Fadogen";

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

/// Ensures the data directory exists (for SQLite).
pub fn ensure_dirs() -> Result<()> {
    let data_dir = app_data_dir()?.join("data");
    std::fs::create_dir_all(&data_dir)?;
    Ok(())
}
