//! PKI management for local HTTPS development.
//!
//! Generates a root CA certificate and installs it into the OS trust store.
//! Supports macOS, Windows, and Linux.

mod generator;
pub(crate) use generator::vite_certificate;
// Firefox on macOS and Windows imports the roots the system trusts, so only
// Linux, where Firefox and Chrome read NSS databases alone, needs certutil
// (ADR 0027).
#[cfg(target_os = "linux")]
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

use crate::domain::services::error::Result;
#[cfg(any(target_os = "macos", target_os = "windows"))]
use crate::domain::services::error::ServiceError;
use crate::infra::paths;
use serde::Serialize;
use std::path::Path;

#[cfg(any(target_os = "macos", target_os = "windows"))]
use base64::Engine;

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(tag = "status")]
pub enum PkiStatus {
    /// The system trusts the authority. `refused_databases` are the ones of
    /// Firefox or Chrome under Linux that could not get it, which blocks
    /// nothing.
    Ready { refused_databases: Vec<String> },
    /// The setup is still to run. `certutil_command` installs `certutil` where
    /// Linux lacks it, an optional step.
    NeedsInstallation { certutil_command: Option<String> },
}

impl PkiStatus {
    pub(crate) fn needs_installation() -> Self {
        Self::NeedsInstallation {
            certutil_command: missing_certutil_command().map(str::to_owned),
        }
    }
}

/// The command that installs `certutil`, only Linux requiring an external tool
/// for the browsers.
fn missing_certutil_command() -> Option<&'static str> {
    #[cfg(target_os = "linux")]
    if !nss::is_certutil_available() {
        return linux::certutil_install_command();
    }
    None
}

/// Brings the browsers of the user up to date with the authority the system
/// trusts, and returns the databases that refused it. Without `certutil`,
/// which the setup named before it ran, no browser is touched.
#[cfg(target_os = "linux")]
fn trust_in_browsers(cert_path: &Path) -> Vec<String> {
    if !nss::is_certutil_available() {
        log::info!("[PKI] certutil is not installed: Firefox and Chrome are left as they are");
        return Vec::new();
    }
    let Some(homes) = nss::Homes::of_the_user() else {
        return Vec::new();
    };
    match nss::install_to_nss(cert_path, &homes) {
        Ok(refused) => refused
            .iter()
            .map(|database| database.display().to_string())
            .collect(),
        Err(e) => {
            log::warn!("[PKI] Authority not read: {e}");
            Vec::new()
        }
    }
}

/// Firefox and Chrome read the trust store of macOS and of Windows.
#[cfg(not(target_os = "linux"))]
fn trust_in_browsers(_cert_path: &Path) -> Vec<String> {
    Vec::new()
}

/// Whether the system trusts the authority and lets Caddy serve with it. When
/// it does, the browsers of Linux are brought up to date on the way, which
/// asks nobody anything: one installed after the setup trusts the local sites
/// from the next launch on.
pub fn check_pki_status() -> PkiStatus {
    #[cfg(target_os = "linux")]
    {
        if let Ok(binary) = paths::caddy_binary_path()
            && binary.exists()
        {
            let read = super::capabilities::read_net_bind_capability(&binary);
            if let Err(e) = &read {
                log::warn!("[PKI] Caddy capability not read: {e:?}");
            }
            if super::capabilities::capability_calls_for_pki_setup(&read) {
                return PkiStatus::needs_installation();
            }
        }
    }

    match paths::ca_cert_path() {
        Ok(cert_path) if cert_path.exists() && is_trusted(&cert_path).unwrap_or(false) => {
            PkiStatus::Ready {
                refused_databases: trust_in_browsers(&cert_path),
            }
        }
        _ => PkiStatus::needs_installation(),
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
/// elevated pkexec call, avoiding a separate password prompt. Returns the
/// databases of the browsers that refused the authority.
pub fn ensure_pki_ready(caddy_binary: &Path) -> Result<Vec<String>> {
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

    Ok(trust_in_browsers(&cert_path))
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

#[cfg(all(test, target_os = "linux"))]
mod tests;
