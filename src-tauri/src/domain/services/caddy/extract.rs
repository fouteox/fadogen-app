//! Caddy extraction module.
//!
//! Keeps `app_data_dir/bin/caddy` identical to the bundled Caddy binary.

use crate::domain::services::ServiceId;
use crate::domain::services::error::Result;
use crate::infra::{bundled, paths};

/// Ensures Caddy binary is available at `bin_dir()/caddy`.
pub async fn ensure_caddy_extracted() -> Result<()> {
    let binary_name = paths::caddy_binary_name();
    let dest_path = paths::caddy_binary_path()?;
    Ok(
        bundled::extract_bundled_binary(ServiceId::Caddy.display_name(), binary_name, dest_path)
            .await?,
    )
}
