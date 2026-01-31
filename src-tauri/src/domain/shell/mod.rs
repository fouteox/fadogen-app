//! Shell integration module.

mod commands;
mod detection;
mod integration;
mod model;
mod scripts;
mod wrappers;

pub use commands::*;

use crate::error::Result;
use crate::infrastructure::paths;

/// Sets up shell integration at application startup.
pub fn setup_on_startup() -> Result<()> {
    scripts::install_scripts(&paths::scripts_dir()?)?;
    wrappers::install_all_wrappers(&paths::bin_dir()?)?;
    integration::enable_shell_integration()?;

    log::info!("[Shell] Integration setup complete");
    Ok(())
}
