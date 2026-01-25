//! Linux trust store integration.
//!
//! Installs CA certificates using system commands (pkexec for elevation).

use crate::error::{AppError, Result};
use std::path::Path;
use std::process::Command;

/// pkexec exit code when user cancels the authorization dialog.
const PKEXEC_USER_CANCELED: i32 = 126;

/// Linux distribution family.
#[derive(Debug, Clone, Copy)]
enum Distro {
    Debian,
    Fedora,
    Arch,
    Unknown,
}

/// Detects the Linux distribution family from /etc/os-release.
fn detect_distro() -> Distro {
    std::fs::read_to_string("/etc/os-release")
        .map(|content| {
            // Check for ID= or ID_LIKE=
            if content.contains("ID=debian")
                || content.contains("ID=ubuntu")
                || content.contains("ID_LIKE=debian")
            {
                Distro::Debian
            } else if content.contains("ID=fedora")
                || content.contains("ID=rhel")
                || content.contains("ID=centos")
                || content.contains("ID_LIKE=fedora")
            {
                Distro::Fedora
            } else if content.contains("ID=arch") || content.contains("ID_LIKE=arch") {
                Distro::Arch
            } else {
                Distro::Unknown
            }
        })
        .unwrap_or(Distro::Unknown)
}

/// Returns the system certificate path for the detected distribution.
fn system_cert_path() -> &'static str {
    match detect_distro() {
        Distro::Debian => "/usr/local/share/ca-certificates/spin-local.crt",
        Distro::Fedora => "/etc/pki/ca-trust/source/anchors/spin-local.crt",
        Distro::Arch => "/etc/ca-certificates/trust-source/anchors/spin-local.crt",
        Distro::Unknown => "/usr/local/share/ca-certificates/spin-local.crt",
    }
}

/// Checks if the certificate is installed in the system trust store.
pub fn is_trusted(path: &Path) -> Result<bool> {
    let system = Path::new(system_cert_path());
    if !system.exists() {
        return Ok(false);
    }

    // Compare file contents
    let local = std::fs::read(path)?;
    let system_content = std::fs::read(system)?;
    Ok(local == system_content)
}

/// Installs the certificate into the system trust store.
/// Uses pkexec for GUI-based privilege elevation.
pub fn install(path: &Path) -> Result<()> {
    let dest = system_cert_path();
    let path_str = path
        .to_str()
        .ok_or_else(|| AppError::Pki("Invalid certificate path".to_string()))?;

    // Copy certificate with elevated privileges
    let status = Command::new("pkexec")
        .args(["cp", path_str, dest])
        .status()
        .map_err(|e| AppError::Pki(format!("Failed to run pkexec: {}", e)))?;

    if !status.success() {
        if status.code() == Some(PKEXEC_USER_CANCELED) {
            return Err(AppError::Pki(
                "User cancelled authorization dialog".to_string(),
            ));
        }
        return Err(AppError::Pki(format!(
            "Failed to copy certificate (exit code: {:?})",
            status.code()
        )));
    }

    // Update the trust store
    let (cmd, args): (&str, &[&str]) = match detect_distro() {
        Distro::Debian => ("update-ca-certificates", &[]),
        Distro::Fedora => ("update-ca-trust", &["extract"]),
        Distro::Arch => ("trust", &["extract-compat"]),
        Distro::Unknown => ("update-ca-certificates", &[]),
    };

    let status = Command::new("pkexec")
        .arg(cmd)
        .args(args)
        .status()
        .map_err(|e| AppError::Pki(format!("Failed to update trust store: {}", e)))?;

    if !status.success() {
        if status.code() == Some(PKEXEC_USER_CANCELED) {
            return Err(AppError::Pki(
                "User cancelled authorization dialog".to_string(),
            ));
        }
        return Err(AppError::Pki(format!(
            "Trust store update failed (exit code: {:?})",
            status.code()
        )));
    }

    log::info!("[PKI] Certificate installed in Linux trust store");
    Ok(())
}
