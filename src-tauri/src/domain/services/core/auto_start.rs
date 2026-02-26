//! Shared auto-start helper for services.

use std::future::Future;

use crate::domain::services::error::Result;

/// Attempts to auto-start a service, returning whether it started successfully.
///
/// On failure, logs a warning and returns `false` (does not propagate the error).
pub async fn try_auto_start<F, Fut>(display_name: &str, start_fn: F) -> bool
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<()>>,
{
    match start_fn().await {
        Ok(()) => true,
        Err(e) => {
            log::warn!("[{display_name}] Auto-start failed: {e}");
            false
        }
    }
}
