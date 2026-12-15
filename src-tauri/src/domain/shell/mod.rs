//! Shell integration module.
//!
//! Provides cross-platform shell integration via shims:
//! - Installs the version-aware `php` shim, a copy of fadogen-shim
//! - Puts the shims directory, which holds nothing else, first on PATH
//! - Node.js shims (node, npm, npx) are managed by vp (`vp env setup`)

mod extract;
mod integration;
#[cfg(unix)]
mod login;
pub mod project_index;
mod warning;
mod wrappers;
pub(crate) use wrappers::install_all_shims;

pub use extract::ensure_fadogen_shim_extracted;
#[cfg(unix)]
pub use login::{login_shell, login_shell_var};
pub use warning::{ShellWarning, outstanding, uncovered_shell};

use crate::domain::services::error::Result;
use crate::infra::paths;

/// Sets up shell integration at application startup and returns the
/// startup files the user has to complete by hand.
pub fn setup_on_startup() -> Result<Vec<ShellWarning>> {
    install_all_shims(&paths::bin_dir()?, &paths::shims_dir()?)?;

    let warnings = integration::enable_shell_integration()?;

    log::info!("[Shell] Integration setup complete");
    Ok(warnings)
}
