//! Linux trust store integration.
//!
//! Installs CA certificates using system commands (pkexec for elevation).

use super::linux_command::{Distro, pkexec_args, sudo_command};
use crate::domain::services::caddy::capabilities;
use crate::domain::services::error::{Result, ServiceError};
use crate::infra::pkexec;
use std::path::{Path, PathBuf};
use std::process::Command;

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
    let read = capabilities::read_net_bind_capability(caddy_binary);
    if let Err(e) = &read {
        log::warn!("[PKI] Caddy capability not read, setting it anyway: {e:?}");
    }
    let capability_target = capabilities::capability_needs_setting(&read).then_some(caddy_binary);

    let distro = detect_distro();
    let destination = system_cert_path();
    let args = pkexec_args(distro, path, &destination, capability_target)
        .map_err(|e| ServiceError::Pki(e.to_string()))?;
    let status = match Command::new("pkexec").args(args).status() {
        Ok(status) => status,
        // polkit ships with every desktop distribution, but a minimal or
        // server install can lack it: the user gets the same gestures to
        // run through sudo rather than a spawn error.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(ServiceError::PkexecNotFound {
                command: sudo_command(distro, path, &destination, capability_target),
            });
        }
        Err(e) => return Err(ServiceError::Pki(format!("Failed to run pkexec: {e}"))),
    };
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
