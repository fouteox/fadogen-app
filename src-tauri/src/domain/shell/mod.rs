//! Shell integration module.
//!
//! Provides cross-platform shell integration via shims:
//! - Installs the version-aware `php` shim, a copy of fadogen-shim
//! - Puts the bin directory first on PATH
//! - Node.js shims (node, npm, npx) are managed by vp (`vp env setup`)

mod extract;
mod files;
mod integration;
mod wrappers;

pub use extract::ensure_fadogen_shim_extracted;

use crate::domain::services::error::Result;
use crate::infra::paths;

/// The user's login shell: `$SHELL`, else the platform default.
#[cfg(unix)]
pub fn login_shell() -> std::path::PathBuf {
    let default_shell = if cfg!(target_os = "macos") {
        "/bin/zsh"
    } else {
        "/bin/sh"
    };
    std::env::var_os("SHELL").map_or_else(|| default_shell.into(), std::path::PathBuf::from)
}

/// Sets up shell integration at application startup.
pub fn setup_on_startup() -> Result<()> {
    wrappers::install_all_shims(&paths::bin_dir()?)?;

    // Enable shell integration (add bin_dir to PATH)
    integration::enable_shell_integration()?;

    log::info!("[Shell] Integration setup complete");
    Ok(())
}

/// Reinstalls the composer wrapper script.
/// Called after composer download overwrites the wrapper with the raw PHAR.
pub fn reinstall_composer_wrapper() -> Result<()> {
    wrappers::install_composer_wrapper(&paths::bin_dir()?)
}
