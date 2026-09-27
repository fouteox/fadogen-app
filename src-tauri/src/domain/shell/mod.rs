//! Shell integration module.
//!
//! Provides cross-platform shell integration via shims:
//! - Installs the version-aware `php` shim, a copy of fadogen-shim
//! - Puts the shims directory, which holds nothing else, first on PATH
//! - Node.js shims (node, npm, npx) are managed by vp (`vp env setup`)

mod extract;
mod files;
mod integration;
#[cfg(unix)]
mod login;
mod wrappers;

pub use extract::ensure_fadogen_shim_extracted;
#[cfg(unix)]
pub use login::{login_shell, login_shell_var};

use crate::domain::services::error::Result;
use crate::infra::paths;

/// Sets up shell integration at application startup.
pub fn setup_on_startup() -> Result<()> {
    wrappers::install_all_shims(&paths::bin_dir()?, &paths::shims_dir()?)?;

    // Enable shell integration (add shims_dir to PATH)
    integration::enable_shell_integration()?;

    log::info!("[Shell] Integration setup complete");
    Ok(())
}
