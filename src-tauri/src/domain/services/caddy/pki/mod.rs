//! PKI management for local HTTPS development.
//!
//! Generates a root CA certificate and installs it into the OS trust store.
//! Supports macOS, Windows, and Linux.

mod generator;

/// CA certificate name used across all platforms and in Caddyfile.
pub const CA_NAME: &str = "Spin Local CA";

#[cfg(target_os = "linux")]
pub(crate) mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

#[cfg(any(target_os = "macos", target_os = "windows"))]
use base64::Engine;
#[cfg(any(target_os = "macos", target_os = "windows"))]
use crate::error::AppError;
use crate::error::Result;
use crate::infrastructure::paths;
use serde::Serialize;
use std::path::Path;

/// PKI status for frontend communication.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "status")]
pub enum PkiStatus {
    Ready,
    #[cfg(target_os = "linux")]
    MissingCertutil { install_command: String },
    NeedsInstallation,
}

/// Checks PKI status without installing anything.
pub fn check_pki_status() -> PkiStatus {
    #[cfg(target_os = "linux")]
    {
        if !linux::is_certutil_available() {
            return PkiStatus::MissingCertutil {
                install_command: linux::certutil_install_command().to_string(),
            };
        }
    }

    let cert_path = match paths::ca_cert_path() {
        Ok(p) => p,
        Err(_) => return PkiStatus::NeedsInstallation,
    };

    if !cert_path.exists() {
        return PkiStatus::NeedsInstallation;
    }

    match is_trusted(&cert_path) {
        Ok(true) => PkiStatus::Ready,
        _ => PkiStatus::NeedsInstallation,
    }
}

/// Converts PEM to DER format (shared by macOS and Windows).
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub(crate) fn pem_to_der(pem: &str) -> Result<Vec<u8>> {
    let b64: String = pem
        .lines()
        .filter(|l| !l.starts_with("-----"))
        .collect();
    base64::engine::general_purpose::STANDARD
        .decode(&b64)
        .map_err(|e| AppError::Pki(format!("Invalid PEM: {}", e)))
}

/// Clears Caddy's intermediate CA cache so it regenerates with the new root CA.
fn clear_caddy_intermediate_cache() {
    if let Some(dir) = paths::caddy_intermediate_ca_dir() {
        if dir.exists() {
            if let Err(e) = std::fs::remove_dir_all(&dir) {
                log::warn!("[PKI] Failed to clear Caddy intermediate cache: {}", e);
            } else {
                log::info!("[PKI] Cleared Caddy intermediate CA cache");
            }
        }
    }
}

/// Ensures the PKI is ready: CA exists and is trusted by the OS.
/// Should be called at app startup before starting Caddy.
pub fn ensure_pki_ready() -> Result<()> {
    #[cfg(target_os = "linux")]
    if !linux::is_certutil_available() {
        return Err(crate::error::AppError::Pki(format!(
            "certutil is required. Install with: {}",
            linux::certutil_install_command()
        )));
    }

    let generated = generator::ensure_all_certs()?;

    if generated {
        clear_caddy_intermediate_cache();
    }

    let cert_path = paths::ca_cert_path()?;

    if generated || !is_trusted(&cert_path)? {
        install_to_trust_store(&cert_path)?;
    }

    #[cfg(target_os = "linux")]
    linux::install_to_nss(&cert_path)?;

    Ok(())
}

// Platform-specific implementations

#[cfg(target_os = "macos")]
fn is_trusted(path: &Path) -> Result<bool> {
    macos::is_trusted(path)
}

#[cfg(target_os = "windows")]
fn is_trusted(path: &Path) -> Result<bool> {
    windows::is_trusted(path)
}

#[cfg(target_os = "linux")]
fn is_trusted(path: &Path) -> Result<bool> {
    linux::is_trusted(path)
}

#[cfg(target_os = "macos")]
fn install_to_trust_store(path: &Path) -> Result<()> {
    macos::install(path)
}

#[cfg(target_os = "windows")]
fn install_to_trust_store(path: &Path) -> Result<()> {
    windows::install(path)
}

#[cfg(target_os = "linux")]
fn install_to_trust_store(path: &Path) -> Result<()> {
    linux::install(path)
}
