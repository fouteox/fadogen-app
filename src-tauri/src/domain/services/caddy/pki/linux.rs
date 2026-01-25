//! Linux trust store integration.
//!
//! Installs CA certificates using system commands (pkexec for elevation).

use crate::error::{AppError, Result};
use std::path::Path;
use std::process::Command;

/// pkexec exit code when user cancels the authorization dialog.
const PKEXEC_USER_CANCELED: i32 = 126;

/// Checks pkexec command status, returning appropriate error.
fn check_pkexec_status(status: std::process::ExitStatus, context: &str) -> Result<()> {
    if status.success() {
        return Ok(());
    }
    if status.code() == Some(PKEXEC_USER_CANCELED) {
        return Err(AppError::Pki(
            "User cancelled authorization dialog".to_string(),
        ));
    }
    Err(AppError::Pki(format!(
        "{} (exit code: {:?})",
        context,
        status.code()
    )))
}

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
    check_pkexec_status(status, "Failed to copy certificate")?;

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
    check_pkexec_status(status, "Trust store update failed")?;

    log::info!("[PKI] Certificate installed in Linux trust store");
    Ok(())
}

const CA_NICKNAME: &str = "Spin Local CA";

/// Returns the user home directory, or None if not available.
fn user_home() -> Option<std::path::PathBuf> {
    std::env::var("HOME").ok().map(std::path::PathBuf::from)
}

/// NSS database paths for Chrome/Chromium.
fn nss_db_paths() -> Vec<std::path::PathBuf> {
    let Some(home) = user_home() else { return vec![] };
    vec![
        home.join(".pki/nssdb"),                       // Chrome/Chromium
        home.join("snap/chromium/current/.pki/nssdb"), // Chromium snap
    ]
}

/// Firefox profile paths (standard + snap).
fn firefox_profile_paths() -> Vec<std::path::PathBuf> {
    let Some(home) = user_home() else { return vec![] };
    let dirs = [
        home.join(".mozilla/firefox"),
        home.join("snap/firefox/common/.mozilla/firefox"),
    ];

    let mut profiles = Vec::new();
    for dir in dirs {
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() && path.join("cert9.db").exists() {
                    profiles.push(path);
                }
            }
        }
    }
    profiles
}

/// Returns the install command for certutil based on the detected distro.
pub fn certutil_install_command() -> &'static str {
    match detect_distro() {
        Distro::Debian => "sudo apt install libnss3-tools",
        Distro::Fedora => "sudo dnf install nss-tools",
        Distro::Arch => "sudo pacman -S nss",
        Distro::Unknown => "sudo apt install libnss3-tools",
    }
}

/// Checks if certutil is available (public for status check).
pub fn is_certutil_available() -> bool {
    Command::new("which")
        .arg("certutil")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Installs a certificate into a single NSS database.
fn install_cert_to_nss_db(cert_path: &Path, db_path: &Path) -> bool {
    let db = format!("sql:{}", db_path.display());
    let cert_str = cert_path.to_string_lossy();

    // Remove old cert if exists (ignore errors)
    let _ = Command::new("certutil")
        .args(["-D", "-n", CA_NICKNAME, "-d", &db])
        .output();

    // Add certificate with SSL trust
    Command::new("certutil")
        .args(["-A", "-n", CA_NICKNAME, "-t", "C,,", "-i", &*cert_str, "-d", &db])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Installs the certificate into all NSS databases (Chrome + Firefox).
pub fn install_to_nss(cert_path: &Path) -> Result<()> {
    // Chrome/Chromium NSS databases
    for db_path in nss_db_paths() {
        if db_path.exists() {
            if install_cert_to_nss_db(cert_path, &db_path) {
                log::info!("[PKI] Installed in NSS db: {}", db_path.display());
            } else {
                log::warn!("[PKI] Failed to install in NSS db: {}", db_path.display());
            }
        }
    }

    // Firefox profiles
    for profile in firefox_profile_paths() {
        if install_cert_to_nss_db(cert_path, &profile) {
            log::info!("[PKI] Installed in Firefox profile: {}", profile.display());
        } else {
            log::warn!("[PKI] Failed to install in Firefox profile: {}", profile.display());
        }
    }

    Ok(())
}
