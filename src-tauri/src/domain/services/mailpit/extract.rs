//! Mailpit extraction module.
//!
//! Copies the bundled mailpit binary from resources to bin_dir at first launch.

use crate::domain::services::ServiceId;
use crate::domain::services::error::Result;
use crate::infra::{bundled, paths};

/// Ensures mailpit binary is available in bin_dir.
/// Copies from bundled resources if not already present.
pub async fn ensure_mailpit_extracted() -> Result<()> {
    let binary_name = format!("mailpit{}", paths::exe_extension());
    let dest_path = paths::mailpit_binary_path()?;
    Ok(bundled::extract_bundled_binary(
        ServiceId::Mailpit.display_name(),
        &binary_name,
        &dest_path,
    )?)
}
