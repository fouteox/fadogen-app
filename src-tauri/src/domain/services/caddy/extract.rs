//! Caddy extraction module.
//!
//! Copies the bundled Caddy binary to `app_data_dir/bin/caddy` if not already present.

use crate::domain::services::ServiceId;
use crate::domain::services::error::Result;
use crate::infra::{bundled, paths};

/// Ensures Caddy binary is available at `bin_dir()/caddy`.
pub async fn ensure_caddy_extracted(force: bool) -> Result<()> {
    let binary_name = paths::caddy_binary_name();
    let dest_path = paths::caddy_binary_path()?;
    Ok(bundled::extract_bundled_binary(
        ServiceId::Caddy.display_name(),
        &binary_name,
        &dest_path,
        force,
    )?)
}
