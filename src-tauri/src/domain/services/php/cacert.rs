//! Mozilla CA bundle management for PHP TLS.
//!
//! Combines bundled Mozilla CA certificates with Fadogen's local CA
//! to enable PHP's curl and openssl to trust local HTTPS domains.

use std::fs;
use std::path::PathBuf;

use crate::domain::services::error::Result;
use crate::infra::paths;

const FADOGEN_CA_MARKER: &str = "\n# Fadogen Local CA - Added for localhost HTTPS\n";
const CADDY_INTERMEDIATE_MARKER: &str = "\n# Caddy Intermediate CA - For localhost HTTPS chain\n";

/// Returns the path to cacert.pem (shared across all PHP versions).
pub fn cacert_path() -> Result<PathBuf> {
    Ok(paths::config_dir()?.join("php").join("cacert.pem"))
}

/// The SSL directives of php.ini. The bundle keeps its path for life and the
/// launch puts it there, so an ini file written before it names it too.
pub fn ssl_ini_section() -> Result<String> {
    Ok(format!(
        "; === SSL Certificates (SHARED) ===\ncurl.cainfo={path}\nopenssl.cafile={path}\n",
        path = super::config::ini_quoted(&cacert_path()?)
    ))
}

/// Ensures cacert.pem exists by copying from resources.
pub fn ensure_cacert(force: bool) -> Result<()> {
    let dest = cacert_path()?;
    if !force && dest.exists() {
        return Ok(());
    }

    let source = paths::resolve_resource("resources/cacert.pem")?;

    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }

    fs::copy(&source, &dest)?;
    log::info!("[PHP] Copied cacert.pem to {}", dest.display());
    Ok(())
}

/// Adds/updates Fadogen Local CA in cacert.pem.
pub fn ensure_fadogen_ca_in_cacert() -> Result<()> {
    let cacert = cacert_path()?;
    let ca_cert = paths::ca_cert_path()?;

    if !cacert.exists() {
        ensure_cacert(false)?;
    }

    if !cacert.exists() {
        log::warn!("[PHP] cacert.pem still missing, cannot add Fadogen CA");
        return Ok(());
    }

    if !ca_cert.exists() {
        log::warn!("[PHP] Fadogen CA not found, skipping cacert update");
        return Ok(());
    }

    // Read current content and remove old Fadogen CA section
    let mut content = fs::read_to_string(&cacert)?;
    if let Some(pos) = content.find(FADOGEN_CA_MARKER) {
        content.truncate(pos);
    }

    // Append current Fadogen CA
    let fadogen_ca = fs::read_to_string(&ca_cert)?;
    content.push_str(FADOGEN_CA_MARKER);
    content.push_str(&fadogen_ca);

    fs::write(&cacert, content)?;
    log::info!("[PHP] Updated cacert.pem with Fadogen Local CA");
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
