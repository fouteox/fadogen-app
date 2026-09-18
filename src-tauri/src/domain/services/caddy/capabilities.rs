//! Linux capability management for Caddy.
//!
//! Checks `cap_net_bind_service` so Caddy can bind to ports 80/443 without root.
//! The capability is applied via the PKI trust store setup (single pkexec call).

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::domain::services::error::ServiceError;

const GETCAP: &str = "getcap";

/// Directories searched after the `PATH`. Debian keeps `getcap` in `/usr/sbin`,
/// which the `PATH` of a regular user leaves out.
#[cfg(target_os = "linux")]
const SYSTEM_TOOL_DIRS: [&str; 2] = ["/usr/sbin", "/sbin"];

/// Why the capability of a binary could not be read. Neither case says
/// anything about the capability itself.
#[derive(Debug, PartialEq, Eq)]
pub enum CapabilityReadError {
    ToolNotFound,
    ToolFailed(String),
}

impl From<CapabilityReadError> for ServiceError {
    fn from(error: CapabilityReadError) -> Self {
        match error {
            CapabilityReadError::ToolNotFound => Self::CapabilityToolNotFound,
            CapabilityReadError::ToolFailed(detail) => Self::CapabilityUnreadable(detail),
        }
    }
}

/// Reads whether the Caddy binary already has `cap_net_bind_service`.
#[cfg(target_os = "linux")]
pub fn read_net_bind_capability(binary: &Path) -> Result<bool, CapabilityReadError> {
    let fallback_dirs = SYSTEM_TOOL_DIRS.map(PathBuf::from);
    read_net_bind_capability_in(binary, std::env::var_os("PATH").as_deref(), &fallback_dirs)
}

/// Gate of the Caddy startup: only a capability read as absent sends the user
/// to the PKI setup, a failed read is reported as such.
pub fn require_net_bind_capability(
    read: Result<bool, CapabilityReadError>,
) -> Result<(), ServiceError> {
    if read? {
        Ok(())
    } else {
        Err(ServiceError::ConfigGeneration(
            "Caddy requires port-binding capability. Complete PKI setup first.".into(),
        ))
    }
}

/// Whether the PKI status asks for the setup on account of the capability.
/// A failed read does not: the setup would not fix it, and the Caddy startup
/// reports it under its own error.
pub fn capability_calls_for_pki_setup(read: &Result<bool, CapabilityReadError>) -> bool {
    matches!(read, Ok(false))
}

/// Whether the elevated PKI setup sets the capability. A failed read does:
/// `setcap` is idempotent, and pkexec runs it under its own safe `PATH`.
pub fn capability_needs_setting(read: &Result<bool, CapabilityReadError>) -> bool {
    !matches!(read, Ok(true))
}

fn read_net_bind_capability_in(
    binary: &Path,
    path_var: Option<&OsStr>,
    fallback_dirs: &[PathBuf],
) -> Result<bool, CapabilityReadError> {
    let getcap =
        resolve_getcap(path_var, fallback_dirs).ok_or(CapabilityReadError::ToolNotFound)?;
    let output = Command::new(&getcap)
        .arg(binary)
        .output()
        .map_err(|e| CapabilityReadError::ToolFailed(format!("{}: {e}", getcap.display())))?;

    if String::from_utf8_lossy(&output.stdout).contains("cap_net_bind_service") {
        return Ok(true);
    }
    // getcap exits 0 even when it could not read the file, and only says so
    // on stderr. A binary without any capability leaves both streams empty.
    let complaint = String::from_utf8_lossy(&output.stderr);
    let complaint = complaint.trim();
    if !output.status.success() || !complaint.is_empty() {
        return Err(CapabilityReadError::ToolFailed(if complaint.is_empty() {
            format!("{} exited with {}", getcap.display(), output.status)
        } else {
            complaint.to_string()
        }));
    }
    Ok(false)
}

/// Finds `getcap` in the directories of `path_var` first, then in `fallback_dirs`.
/// Relative and empty `PATH` entries are skipped, so the working directory
/// never provides the tool.
fn resolve_getcap(path_var: Option<&OsStr>, fallback_dirs: &[PathBuf]) -> Option<PathBuf> {
    let dirs = path_var
        .into_iter()
        .flat_map(std::env::split_paths)
        .chain(fallback_dirs.iter().cloned())
        .filter(|dir| dir.is_absolute());
    let search_path = std::env::join_paths(dirs).ok()?;
    let cwd = std::env::current_dir().unwrap_or_default();
    which::which_in(GETCAP, Some(search_path), cwd).ok()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// Drops a fake `getcap` that prints `stdout` and `stderr` the way the real
    /// one does, the path first, and always exits 0.
    fn fake_getcap(dir: &Path, stdout: &str, stderr: &str) -> PathBuf {
        let tool = dir.join(GETCAP);
        std::fs::write(
            &tool,
            format!("#!/bin/sh\nprintf '%s' \"{stdout}\"\nprintf '%s' \"{stderr}\" >&2\n"),
        )
        .unwrap();
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
        tool
    }

    #[test]
    fn only_an_absent_capability_sends_the_user_to_the_pki_setup() {
        assert!(require_net_bind_capability(Ok(true)).is_ok());
        assert!(matches!(
            require_net_bind_capability(Ok(false)),
            Err(ServiceError::ConfigGeneration(detail)) if detail.contains("Complete PKI setup first")
        ));
        assert!(matches!(
            require_net_bind_capability(Err(CapabilityReadError::ToolNotFound)),
            Err(ServiceError::CapabilityToolNotFound)
        ));
        assert!(matches!(
            require_net_bind_capability(Err(CapabilityReadError::ToolFailed("denied".into()))),
            Err(ServiceError::CapabilityUnreadable(detail)) if detail == "denied"
        ));

        assert!(capability_needs_setting(&Ok(false)));
        assert!(!capability_needs_setting(&Ok(true)));
        assert!(capability_needs_setting(&Err(
            CapabilityReadError::ToolNotFound
        )));

        assert!(capability_calls_for_pki_setup(&Ok(false)));
        assert!(!capability_calls_for_pki_setup(&Ok(true)));
        assert!(!capability_calls_for_pki_setup(&Err(
            CapabilityReadError::ToolNotFound
        )));
    }

    #[test]
    fn a_tool_living_only_in_a_fallback_dir_is_found_outside_the_path() {
        let user_bin = tempfile::tempdir().unwrap();
        let sbin = tempfile::tempdir().unwrap();
        let tool = fake_getcap(sbin.path(), "", "");

        let resolved = resolve_getcap(
            Some(user_bin.path().as_os_str()),
            &[sbin.path().to_path_buf()],
        );

        assert_eq!(resolved, Some(tool));
    }

    #[test]
    fn the_path_wins_over_the_fallback_dirs() {
        let user_bin = tempfile::tempdir().unwrap();
        let sbin = tempfile::tempdir().unwrap();
        let from_path = fake_getcap(user_bin.path(), "", "");
        fake_getcap(sbin.path(), "", "");

        let resolved = resolve_getcap(
            Some(user_bin.path().as_os_str()),
            &[sbin.path().to_path_buf()],
        );

        assert_eq!(resolved, Some(from_path));
    }

    #[test]
    fn a_file_that_is_not_executable_is_not_a_tool() {
        let sbin = tempfile::tempdir().unwrap();
        let tool = fake_getcap(sbin.path(), "", "");
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o644)).unwrap();

        assert_eq!(resolve_getcap(None, &[sbin.path().to_path_buf()]), None);
    }

    #[test]
    fn a_relative_path_entry_never_provides_the_tool() {
        let cwd = std::env::current_dir().unwrap();
        let here = tempfile::tempdir_in(&cwd).unwrap();
        fake_getcap(here.path(), "", "");
        let relative = here.path().strip_prefix(&cwd).unwrap();

        assert_eq!(resolve_getcap(Some(relative.as_os_str()), &[]), None);
    }

    #[test]
    fn a_capability_is_read_through_a_tool_outside_the_path() {
        let user_bin = tempfile::tempdir().unwrap();
        let sbin = tempfile::tempdir().unwrap();
        fake_getcap(sbin.path(), "$1 cap_net_bind_service=ep", "");

        let read = read_net_bind_capability_in(
            Path::new("/opt/caddy"),
            Some(user_bin.path().as_os_str()),
            &[sbin.path().to_path_buf()],
        );

        assert_eq!(read, Ok(true));
    }

    #[test]
    fn a_silent_tool_means_the_capability_is_absent() {
        let sbin = tempfile::tempdir().unwrap();
        fake_getcap(sbin.path(), "", "");

        let read = read_net_bind_capability_in(
            Path::new("/opt/caddy"),
            None,
            &[sbin.path().to_path_buf()],
        );

        assert_eq!(read, Ok(false));
    }

    #[test]
    fn a_tool_found_nowhere_is_not_an_absent_capability() {
        let user_bin = tempfile::tempdir().unwrap();
        let sbin = tempfile::tempdir().unwrap();

        let read = read_net_bind_capability_in(
            Path::new("/opt/caddy"),
            Some(user_bin.path().as_os_str()),
            &[sbin.path().to_path_buf()],
        );

        assert_eq!(read, Err(CapabilityReadError::ToolNotFound));
    }

    /// `getcap` exits 0 even when `cap_get_file` fails, and says so on stderr.
    #[test]
    fn a_tool_complaining_on_stderr_is_not_an_absent_capability() {
        let sbin = tempfile::tempdir().unwrap();
        fake_getcap(
            sbin.path(),
            "",
            "Failed to get capabilities of file '$1' (Permission denied)",
        );

        let read = read_net_bind_capability_in(
            Path::new("/opt/caddy"),
            None,
            &[sbin.path().to_path_buf()],
        );

        assert_eq!(
            read,
            Err(CapabilityReadError::ToolFailed(
                "Failed to get capabilities of file '/opt/caddy' (Permission denied)".into()
            ))
        );
    }
}
