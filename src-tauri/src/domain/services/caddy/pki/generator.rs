//! CA certificate generation using rcgen.
//!
//! Generates a self-signed root CA certificate for local HTTPS development.

use crate::error::{AppError, Result};
use crate::infrastructure::paths;
use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, GeneralSubtree, IsCa,
    KeyUsagePurpose, NameConstraints,
};
use std::fs;
use time::{Duration, OffsetDateTime};

/// CA certificate validity period in days (10 years).
const CA_VALIDITY_DAYS: i64 = 3650;

/// Generates a root CA certificate if it doesn't exist.
/// Returns true if a new certificate was generated.
pub fn ensure_ca_exists() -> Result<bool> {
    let cert_path = paths::ca_cert_path()?;
    let key_path = paths::ca_key_path()?;

    // Already exists
    if cert_path.exists() && key_path.exists() {
        return Ok(false);
    }

    // Create directory
    fs::create_dir_all(paths::pki_dir()?)?;

    // Generate key pair
    let key_pair =
        rcgen::KeyPair::generate().map_err(|e| AppError::Pki(format!("Key generation: {}", e)))?;

    // Configure CA certificate
    let mut params = CertificateParams::default();

    // Distinguished Name
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, "Spin Local CA");
    dn.push(DnType::OrganizationName, "Spin");
    params.distinguished_name = dn;

    // CA settings
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];

    // Name Constraints: restrict CA to only sign certificates for *.localhost
    // This prevents the CA from being used to sign certificates for real domains
    // even if the private key is compromised
    params.name_constraints = Some(NameConstraints {
        permitted_subtrees: vec![GeneralSubtree::DnsName("localhost".to_string())],
        excluded_subtrees: vec![],
    });

    // Validity
    params.not_before = OffsetDateTime::now_utc();
    params.not_after = OffsetDateTime::now_utc() + Duration::days(CA_VALIDITY_DAYS);

    // Generate self-signed certificate
    let cert = params
        .self_signed(&key_pair)
        .map_err(|e| AppError::Pki(format!("Certificate generation: {}", e)))?;

    // Save certificate and key
    fs::write(&cert_path, cert.pem())?;
    fs::write(&key_path, key_pair.serialize_pem())?;

    // Restrict permissions on private key (Unix only)
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&key_path, fs::Permissions::from_mode(0o600))?;
    }

    log::info!(
        "[PKI] Generated root CA certificate: {}",
        cert_path.display()
    );

    Ok(true)
}
