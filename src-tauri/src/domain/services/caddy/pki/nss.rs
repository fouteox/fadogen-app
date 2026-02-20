//! NSS (Network Security Services) certificate integration for Firefox and Chrome.
//!
//! Shared across macOS and Linux — certutil commands are identical on both platforms.

use super::CA_NAME;
use std::path::{Path, PathBuf};
use std::process::Command;

fn home_dir() -> Option<PathBuf> {
    std::env::var("HOME").ok().map(PathBuf::from)
}

pub fn is_certutil_available() -> bool {
    Command::new("which")
        .arg("certutil")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn install_cert_to_nss_db(cert_path: &Path, db_path: &Path) -> bool {
    let db = format!("sql:{}", db_path.display());
    let cert_str = cert_path.to_string_lossy();

    let _ = Command::new("certutil")
        .args(["-D", "-n", CA_NAME, "-d", &db])
        .output();

    Command::new("certutil")
        .args([
            "-A", "-n", CA_NAME, "-t", "C,,", "-i", &*cert_str, "-d", &db,
        ])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn firefox_profile_paths() -> Vec<PathBuf> {
    let Some(home) = home_dir() else {
        return vec![];
    };

    #[cfg(target_os = "macos")]
    let base_dirs = vec![home.join("Library/Application Support/Firefox/Profiles")];

    #[cfg(target_os = "linux")]
    let base_dirs = vec![
        home.join(".mozilla/firefox"),
        home.join("snap/firefox/common/.mozilla/firefox"),
    ];

    let mut profiles = Vec::new();
    for dir in base_dirs {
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

#[cfg(target_os = "linux")]
fn chrome_nss_db_paths() -> Vec<PathBuf> {
    let Some(home) = home_dir() else {
        return vec![];
    };
    vec![
        home.join(".pki/nssdb"),
        home.join("snap/chromium/current/.pki/nssdb"),
    ]
}

/// Installs the certificate into all NSS databases.
///
/// On macOS, only Firefox profiles are handled (Chrome uses the system keychain).
/// On Linux, Chrome/Chromium NSS databases are also included.
pub fn install_to_nss(cert_path: &Path) {
    #[cfg(target_os = "linux")]
    for db_path in chrome_nss_db_paths() {
        if db_path.exists() {
            if install_cert_to_nss_db(cert_path, &db_path) {
                log::info!("[PKI] Installed in NSS db: {}", db_path.display());
            } else {
                log::warn!("[PKI] Failed to install in NSS db: {}", db_path.display());
            }
        }
    }

    for profile in firefox_profile_paths() {
        if install_cert_to_nss_db(cert_path, &profile) {
            log::info!("[PKI] Installed in Firefox profile: {}", profile.display());
        } else {
            log::warn!(
                "[PKI] Failed to install in Firefox profile: {}",
                profile.display()
            );
        }
    }
}
