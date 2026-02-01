//! Mozilla CA bundle management for PHP TLS.
//!
//! Combines bundled Mozilla CA certificates with Spin's local CA
//! to enable PHP's curl and openssl to trust local HTTPS domains.

use crate::error::{AppError, Result};
use crate::infrastructure::paths;
use std::fs;
use std::path::PathBuf;
use tauri::{AppHandle, Manager};

const SPIN_CA_MARKER: &str = "\n# Spin Local CA - Added for localhost HTTPS\n";
const CADDY_INTERMEDIATE_MARKER: &str = "\n# Caddy Intermediate CA - For localhost HTTPS chain\n";

/// Returns the path to cacert.pem (shared across all PHP versions).
pub fn cacert_path() -> Result<PathBuf> {
    Ok(paths::config_dir()?.join("php").join("cacert.pem"))
}

/// Returns the SSL directives for php.ini if cacert.pem exists.
pub fn ssl_ini_section() -> Option<String> {
    let path = cacert_path().ok()?;
    if !path.exists() {
        return None;
    }
    Some(format!(
        "; === SSL Certificates (SHARED) ===\ncurl.cainfo=\"{path}\"\nopenssl.cafile=\"{path}\"\n",
        path = path.to_string_lossy()
    ))
}

/// Ensures cacert.pem exists by copying from resources.
pub fn ensure_cacert(app: &AppHandle) -> Result<()> {
    let dest = cacert_path()?;
    if dest.exists() {
        return Ok(());
    }

    let source = get_resource_path(app, "cacert.pem")?;

    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }

    fs::copy(&source, &dest)?;
    log::info!("[PHP] Copied cacert.pem to {}", dest.display());
    Ok(())
}

/// Adds/updates Spin Local CA in cacert.pem.
pub fn ensure_spin_ca_in_cacert(app: &AppHandle) -> Result<()> {
    let cacert = cacert_path()?;
    let ca_cert = paths::ca_cert_path()?;

    if !cacert.exists() {
        ensure_cacert(app)?;
    }

    if !cacert.exists() {
        log::warn!("[PHP] cacert.pem still missing, cannot add Spin CA");
        return Ok(());
    }

    if !ca_cert.exists() {
        log::warn!("[PHP] Spin CA not found, skipping cacert update");
        return Ok(());
    }

    // Read current content and remove old Spin CA section
    let mut content = fs::read_to_string(&cacert)?;
    if let Some(pos) = content.find(SPIN_CA_MARKER) {
        content.truncate(pos);
    }

    // Append current Spin CA
    let spin_ca = fs::read_to_string(&ca_cert)?;
    content.push_str(SPIN_CA_MARKER);
    content.push_str(&spin_ca);

    fs::write(&cacert, content)?;
    log::info!("[PHP] Updated cacert.pem with Spin Local CA");
    Ok(())
}

/// Updates existing php.ini files to include SSL directives.
pub fn update_existing_php_ini_ssl() -> Result<()> {
    let ssl_section = match ssl_ini_section() {
        Some(s) => s,
        None => return Ok(()),
    };

    let php_config_base = paths::config_dir()?.join("php");
    if !php_config_base.exists() {
        return Ok(());
    }

    for entry in fs::read_dir(&php_config_base)?.flatten() {
        if !entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            continue;
        }

        let ini_path = entry.path().join("php.ini");
        if !ini_path.exists() {
            continue;
        }

        let content = fs::read_to_string(&ini_path)?;
        if content.contains("curl.cainfo") {
            continue;
        }

        let updated = match content.find("; === Extensions ===") {
            Some(pos) => format!("{}{}\n{}", &content[..pos], ssl_section, &content[pos..]),
            None => format!("{}\n{}", ssl_section, content),
        };

        fs::write(&ini_path, updated)?;
        log::info!("[PHP] Added SSL config to {}", ini_path.display());
    }

    Ok(())
}

/// Adds Caddy's intermediate CA to cacert.pem for full chain validation.
///
/// Caddy generates its own intermediate CA signed by our root CA. Domain certificates
/// are signed by this intermediate. For PHP to validate the full chain, we need
/// to include this intermediate CA in cacert.pem.
pub fn ensure_caddy_intermediate_in_cacert() -> Result<()> {
    let cacert = cacert_path()?;
    let intermediate = paths::caddy_intermediate_ca_dir()?.join("intermediate.crt");

    if !intermediate.exists() {
        log::debug!("[PHP] Caddy intermediate CA not found yet");
        return Ok(());
    }

    if !cacert.exists() {
        log::debug!("[PHP] cacert.pem not found, skipping intermediate CA");
        return Ok(());
    }

    let mut content = fs::read_to_string(&cacert)?;

    // Remove old intermediate CA section if present (Caddy may regenerate it)
    if let Some(pos) = content.find(CADDY_INTERMEDIATE_MARKER) {
        // Find the end of the certificate (next marker or end of file)
        let end_pos = content[pos + CADDY_INTERMEDIATE_MARKER.len()..]
            .find("\n# ")
            .map(|p| pos + CADDY_INTERMEDIATE_MARKER.len() + p)
            .unwrap_or(content.len());
        content = format!("{}{}", &content[..pos], &content[end_pos..]);
    }

    // Append current intermediate CA
    let intermediate_pem = fs::read_to_string(&intermediate)?;
    content.push_str(CADDY_INTERMEDIATE_MARKER);
    content.push_str(&intermediate_pem);

    fs::write(&cacert, content)?;
    log::info!("[PHP] Updated cacert.pem with Caddy intermediate CA");
    Ok(())
}

/// Resolves resource path (production or dev).
fn get_resource_path(app: &AppHandle, name: &str) -> Result<PathBuf> {
    // Production: Tauri resource directory
    if let Ok(resource_dir) = app.path().resource_dir() {
        let path = resource_dir.join(name);
        if path.exists() {
            return Ok(path);
        }
    }

    // Dev fallback: src-tauri/resources/
    let dev_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("resources")
        .join(name);
    if dev_path.exists() {
        return Ok(dev_path);
    }

    Err(AppError::ConfigGeneration(format!(
        "Resource not found: {}",
        name
    )))
}
