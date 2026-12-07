//! Mailpit extraction module.
//!
//! Installs the bundled mailpit binary in bin_dir, as `bundled::Refresh`
//! decides.

use crate::domain::services::ServiceId;
use crate::domain::services::error::Result;
use crate::infra::{bundled, paths};

/// Ensures mailpit binary is available in bin_dir.
pub async fn ensure_mailpit_extracted(refresh: bundled::Refresh) -> Result<()> {
    let binary_name = format!("mailpit{}", paths::exe_extension());
    let dest_path = paths::mailpit_binary_path()?;
    Ok(bundled::extract_bundled_binary(
        ServiceId::Mailpit.display_name(),
        binary_name,
        dest_path,
        refresh,
    )
    .await?)
}
