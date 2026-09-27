//! PKI management for local HTTPS development.
//!
//! Generates a root CA certificate and installs it into the OS trust store.
//! Supports macOS, Windows, and Linux.

mod generator;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod nss;

pub use crate::shared::constants::pki::CA_NAME;

#[cfg(target_os = "linux")]
pub(crate) mod linux;
#[cfg(any(target_os = "linux", test))]
#[cfg(unix)]
mod linux_command;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

use crate::domain::services::error::{Result, ServiceError};
use crate::infra::paths;
use serde::Serialize;
use std::path::Path;

#[cfg(any(target_os = "macos", target_os = "windows"))]
use base64::Engine;

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(tag = "status")]
pub enum PkiStatus {
    Ready,
    /// Variant is never constructed on non-Linux platforms.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    MissingCertutil {
        install_command: String,
    },
    NeedsInstallation,
}

pub fn check_pki_status() -> PkiStatus {
    #[cfg(target_os = "linux")]
    {
        if !nss::is_certutil_available() {
            return PkiStatus::MissingCertutil {
                install_command: linux::certutil_install_command().to_string(),
            };
        }
        if let Ok(binary) = paths::caddy_binary_path()
            && binary.exists()
        {
            let read = super::capabilities::read_net_bind_capability(&binary);
            if let Err(e) = &read {
                log::warn!("[PKI] Caddy capability not read: {e:?}");
            }
            if super::capabilities::capability_calls_for_pki_setup(&read) {
                return PkiStatus::NeedsInstallation;
            }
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

#[cfg(any(target_os = "macos", target_os = "windows"))]
pub(crate) fn pem_to_der(pem: &str) -> Result<Vec<u8>> {
    let b64: String = pem.lines().filter(|l| !l.starts_with("-----")).collect();
    base64::engine::general_purpose::STANDARD
        .decode(&b64)
        .map_err(|e| ServiceError::Pki(format!("Invalid PEM: {}", e)))
}

fn clear_caddy_intermediate_cache() {
    if let Ok(dir) = paths::caddy_intermediate_ca_dir()
        && dir.exists()
    {
        if let Err(e) = std::fs::remove_dir_all(&dir) {
            log::warn!("[PKI] Failed to clear Caddy intermediate cache: {}", e);
        } else {
            log::info!("[PKI] Cleared Caddy intermediate CA cache");
        }
    }
}

/// Generates PKI certificates if they don't already exist.
/// Does not install to the OS trust store (no user dialogs).
/// Called at app startup to ensure cert files exist for Caddy.
pub fn ensure_certs_generated() -> Result<()> {
    let generated = generator::ensure_all_certs()?;
    if generated {
        clear_caddy_intermediate_cache();
    }
    Ok(())
}

/// Ensures the PKI is ready: CA exists and is trusted by the OS.
/// Should be called only when the user explicitly requests it (PKI setup dialog).
///
/// On Linux, `caddy_binary` is used to set `cap_net_bind_service` in the same
/// elevated pkexec call, avoiding a separate password prompt.
pub fn ensure_pki_ready(caddy_binary: &Path) -> Result<()> {
    #[cfg(target_os = "linux")]
    if !nss::is_certutil_available() {
        return Err(ServiceError::Pki(format!(
            "certutil is required. Install with: {}",
            linux::certutil_install_command()
        )));
    }

    let generated = generator::ensure_all_certs()?;

    if generated {
        clear_caddy_intermediate_cache();
    }

    let cert_path = paths::ca_cert_path()?;
    let needs_trust = generated || !is_trusted(&cert_path)?;

    #[cfg(target_os = "linux")]
    let needs_capability = super::capabilities::capability_needs_setting(
        &super::capabilities::read_net_bind_capability(caddy_binary),
    );
    #[cfg(not(target_os = "linux"))]
    let needs_capability = false;

    if needs_trust || needs_capability {
        install_to_trust_store(&cert_path, caddy_binary)?;
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    install_to_nss_databases(&cert_path);

    Ok(())
}

/// Installs the CA cert into NSS databases (Firefox profiles, Chrome on Linux).
///
/// On macOS, certutil is optional, logs a warning if missing and continues.
/// On Linux, this is only called after the certutil check in `ensure_pki_ready`.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn install_to_nss_databases(cert_path: &Path) {
    if !nss::is_certutil_available() {
        log::warn!(
            "[PKI] certutil not found, skipping NSS installation (Firefox may need manual trust)"
        );
        return;
    }
    nss::install_to_nss(cert_path);
}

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
fn install_to_trust_store(path: &Path, _caddy_binary: &Path) -> Result<()> {
    macos::install(path)
}

#[cfg(target_os = "windows")]
fn install_to_trust_store(path: &Path, _caddy_binary: &Path) -> Result<()> {
    windows::install(path)
}

#[cfg(target_os = "linux")]
fn install_to_trust_store(path: &Path, caddy_binary: &Path) -> Result<()> {
    linux::install(path, caddy_binary)
}
