//! Linux trust store integration.
//!
//! Installs CA certificates using system commands (pkexec for elevation).

use crate::domain::services::caddy::capabilities;
use crate::domain::services::error::{Result, ServiceError};
use crate::infra::pkexec;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, Copy)]
enum Distro {
    Debian,
    Fedora,
    Arch,
    Unknown,
}

fn detect_distro() -> Distro {
    std::fs::read_to_string("/etc/os-release")
        .map(|content| {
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
        "fadogen-local-dev.crt"
    } else {
        "fadogen-local.crt"
    }
}

fn system_cert_dir() -> &'static str {
    match detect_distro() {
        Distro::Debian | Distro::Unknown => "/usr/local/share/ca-certificates",
        Distro::Fedora => "/etc/pki/ca-trust/source/anchors",
        Distro::Arch => "/etc/ca-certificates/trust-source/anchors",
    }
}

fn system_cert_path() -> PathBuf {
    Path::new(system_cert_dir()).join(system_cert_filename())
}

pub fn is_trusted(path: &Path) -> Result<bool> {
    let system = system_cert_path();
    if !system.exists() {
        return Ok(false);
    }

    let local = std::fs::read(path)?;
    let system_content = std::fs::read(system)?;
    Ok(local == system_content)
}

/// Performs all elevated operations in a single pkexec call: copy cert to trust store,
/// update trust database, and optionally set `cap_net_bind_service` on Caddy.
pub fn install(path: &Path, caddy_binary: &Path) -> Result<()> {
    let dest = system_cert_path();
    let path_str = path
        .to_str()
        .ok_or_else(|| ServiceError::Pki("Invalid certificate path".to_string()))?;
    let dest_str = dest
        .to_str()
        .ok_or_else(|| ServiceError::Pki("Invalid destination path".to_string()))?;

    let update_trust_cmd = match detect_distro() {
        Distro::Debian | Distro::Unknown => "update-ca-certificates",
        Distro::Fedora => "update-ca-trust extract",
        Distro::Arch => "trust extract-compat",
    };

    let mut script = format!("cp '{path_str}' '{dest_str}' && {update_trust_cmd}");

    let read = capabilities::read_net_bind_capability(caddy_binary);
    if let Err(e) = &read {
        log::warn!("[PKI] Caddy capability not read, setting it anyway: {e:?}");
    }
    if capabilities::capability_needs_setting(&read) {
        let caddy_str = caddy_binary
            .to_str()
            .ok_or_else(|| ServiceError::Pki("Non-UTF8 Caddy binary path".to_string()))?;
        script.push_str(&format!(
            " && setcap cap_net_bind_service=+ep '{caddy_str}'"
        ));
    }

    let status = Command::new("pkexec")
        .args(["sh", "-c", &script])
        .status()
        .map_err(|e| ServiceError::Pki(format!("Failed to run pkexec: {}", e)))?;
    pkexec::check_status(status, "Failed to install certificate and configure system")
        .map_err(ServiceError::Pki)?;

    log::info!("[PKI] Certificate installed in Linux trust store");
    Ok(())
}

pub fn certutil_install_command() -> &'static str {
    match detect_distro() {
        Distro::Debian => "sudo apt install libnss3-tools",
        Distro::Fedora => "sudo dnf install nss-tools",
        Distro::Arch => "sudo pacman -S nss",
        Distro::Unknown => "sudo apt install libnss3-tools",
    }
}
