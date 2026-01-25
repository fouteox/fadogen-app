//! PKI management for local HTTPS development.
//!
//! Generates a root CA certificate and installs it into the OS trust store.
//! Supports macOS, Windows, and Linux.

mod generator;

#[cfg(target_os = "linux")]
mod linux;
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
use std::path::Path;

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

/// Ensures the PKI is ready: CA exists and is trusted by the OS.
/// Should be called at app startup before starting Caddy.
pub fn ensure_pki_ready() -> Result<()> {
    // 1. Generate CA if necessary
    let generated = generator::ensure_ca_exists()?;

    let cert_path = paths::ca_cert_path()?;

    // 2. Install to trust store if newly generated or not yet trusted
    if generated || !is_trusted(&cert_path)? {
        install_to_trust_store(&cert_path)?;
    }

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
