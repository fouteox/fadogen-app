//! Windows trust store integration using schannel.
//!
//! Installs CA certificates into the Windows Certificate Store.

use super::pem_to_der;
use crate::domain::services::error::{Result, ServiceError};
use schannel::cert_context::{CertContext, HashAlgorithm};
use schannel::cert_store::{CertAdd, CertStore};
use std::path::Path;

/// Loads DER bytes from a PEM file.
fn load_der(path: &Path) -> Result<Vec<u8>> {
    let pem = std::fs::read_to_string(path)?;
    pem_to_der(&pem)
}

/// Checks if the certificate is in the Root store.
pub fn is_trusted(path: &Path) -> Result<bool> {
    let der = load_der(path)?;
    let cert = CertContext::new(&der)
        .map_err(|e| ServiceError::Pki(format!("Invalid certificate: {}", e)))?;

    let store = CertStore::open_current_user("Root")
        .map_err(|e| ServiceError::Pki(format!("Cannot open Root store: {}", e)))?;

    let cert_fingerprint = cert
        .fingerprint(HashAlgorithm::sha1())
        .map_err(|e| ServiceError::Pki(format!("Cannot compute fingerprint: {}", e)))?;

    Ok(store
        .certs()
        .any(|c| c.fingerprint(HashAlgorithm::sha1()).ok() == Some(cert_fingerprint.clone())))
}

/// Installs the certificate into the current user's Root store.
pub fn install(path: &Path) -> Result<()> {
    let der = load_der(path)?;
    let cert = CertContext::new(&der)
        .map_err(|e| ServiceError::Pki(format!("Invalid certificate: {}", e)))?;

    let mut store = CertStore::open_current_user("Root")
        .map_err(|e| ServiceError::Pki(format!("Cannot open Root store: {}", e)))?;

    store
        .add_cert(&cert, CertAdd::ReplaceExisting)
        .map_err(|e| ServiceError::Pki(format!("Failed to add certificate: {}", e)))?;

    log::info!("[PKI] Certificate installed in Windows trust store");
    Ok(())
}
