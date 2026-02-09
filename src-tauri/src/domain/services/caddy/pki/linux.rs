//! Linux trust store integration.
//!
//! Installs CA certificates using system commands (pkexec for elevation).

use crate::error::{AppError, Result};
use crate::infrastructure::pkexec;
use std::path::{Path, PathBuf};
use std::process::Command;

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

fn system_cert_filename() -> &'static str {
    if cfg!(debug_assertions) {
        "spin-local-dev.crt"
    } else {
        "spin-local.crt"
    }
}

fn system_cert_dir() -> &'static str {
    match detect_distro() {
        Distro::Debian | Distro::Unknown => "/usr/local/share/ca-certificates",
        Distro::Fedora => "/etc/pki/ca-trust/source/anchors",
        Distro::Arch => "/etc/ca-certificates/trust-source/anchors",
    }
}

/// Returns the system certificate path for the detected distribution.
fn system_cert_path() -> PathBuf {
    Path::new(system_cert_dir()).join(system_cert_filename())
}

/// Checks if the certificate is installed in the system trust store.
pub fn is_trusted(path: &Path) -> Result<bool> {
    let system = system_cert_path();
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
    let dest_str = dest
        .to_str()
        .ok_or_else(|| AppError::Pki("Invalid destination path".to_string()))?;

    // Copy certificate with elevated privileges
    let status = Command::new("pkexec")
        .args(["cp", path_str, dest_str])
        .status()
        .map_err(|e| AppError::Pki(format!("Failed to run pkexec: {}", e)))?;
    pkexec::check_status(status, "Failed to copy certificate").map_err(AppError::Pki)?;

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
    pkexec::check_status(status, "Trust store update failed").map_err(AppError::Pki)?;

    log::info!("[PKI] Certificate installed in Linux trust store");
    Ok(())
}

use super::CA_NAME;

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
        .args(["-D", "-n", CA_NAME, "-d", &db])
        .output();

    // Add certificate with SSL trust
    Command::new("certutil")
        .args(["-A", "-n", CA_NAME, "-t", "C,,", "-i", &*cert_str, "-d", &db])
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
