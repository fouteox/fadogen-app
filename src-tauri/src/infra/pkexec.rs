//! Linux pkexec helpers for polkit-based privilege elevation.

use std::process::ExitStatus;

/// pkexec exit code when the user cancels the authorization dialog.
pub const USER_CANCELED: i32 = 126;

/// Checks whether a pkexec command succeeded, returning a descriptive error string on failure.
///
/// Returns `Ok(())` on success, or `Err(message)` describing the failure.
/// The caller is responsible for mapping the string into the appropriate `AppError` variant.
pub fn check_status(status: ExitStatus, context: &str) -> Result<(), String> {
    if status.success() {
        return Ok(());
    }
    if status.code() == Some(USER_CANCELED) {
        return Err("User cancelled authorization dialog".into());
    }
    Err(format!("{context} (exit code: {:?})", status.code()))
}
