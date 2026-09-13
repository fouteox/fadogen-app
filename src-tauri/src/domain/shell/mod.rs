//! Shell integration module.
//!
//! Provides cross-platform shell integration via shims:
//! - Installs version-aware shims for managed tools (php -> fadogen-shim)
//! - Configures PATH to include the bin directory
//! - Node.js shims (node, npm, npx) are managed by vp (`vp env setup`)

mod extract;
mod integration;
mod wrappers;

pub use extract::ensure_fadogen_shim_extracted;

use crate::domain::services::error::Result;
use crate::infra::paths;

/// Sets up shell integration at application startup.
pub fn setup_on_startup() -> Result<()> {
    // Install shims (php -> fadogen-shim)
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
