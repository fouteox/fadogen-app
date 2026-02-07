//! Caddy extraction module.
//!
//! Platform-specific handling:
//! - Dev (all): Uses pre-extracted binary from src-tauri/binaries/ (setcap applied by setup-binaries.ts on Linux)
//! - Prod Linux: Uses /usr/lib/spin/bin/ (moved by postinst with setcap)
//! - Prod macOS/Windows: Copies from bundled resources (no special permissions needed)

use crate::error::Result;
use crate::infrastructure::{bundled, paths};

/// Ensures Caddy binary is available.
/// `caddy_binary_path()` handles dev/prod/platform resolution.
/// Only copies from bundled resources on macOS/Windows prod.
pub async fn ensure_caddy_extracted() -> Result<()> {
    let binary_name = paths::caddy_binary_name();
    let dest_path = paths::caddy_binary_path()?;
    bundled::extract_bundled_binary("Caddy", &binary_name, &dest_path)
}
