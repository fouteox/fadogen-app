//! PKI certificate generation using rcgen.
//!
//! Generates a self-signed root CA certificate and a wildcard server certificate
//! for local HTTPS development.

use crate::domain::services::error::{Result, ServiceError};
use crate::infra::paths;
use crate::shared::constants::pki::{CA_VALIDITY_DAYS, SERVER_VALIDITY_DAYS};
use rcgen::string::Ia5String;
use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, IsCa,
    Issuer, KeyUsagePurpose, SanType,
};
use std::fs;
use std::path::Path;
use time::{Duration, OffsetDateTime};

fn pki_error(context: &str, err: impl std::fmt::Display) -> ServiceError {
    ServiceError::Pki(format!("{}: {}", context, err))
}

fn dns_san(domain: &str) -> Result<SanType> {
    let ia5 = Ia5String::try_from(domain).map_err(|e| pki_error("Invalid SAN", e))?;
    Ok(SanType::DnsName(ia5))
}

fn write_cert_and_key(
    cert_path: &Path,
    cert_pem: &str,
    key_path: &Path,
    key_pem: &str,
) -> Result<()> {
    fs::write(cert_path, cert_pem)?;
    fs::write(key_path, key_pem)?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(key_path, fs::Permissions::from_mode(0o600))?;
    }

    Ok(())
}

/// Ensures all PKI certificates exist (CA + server wildcard).
/// If any certificate is missing, regenerates all (rcgen can't load existing CA).
/// Returns true if CA was newly generated (needs trust store installation).
pub fn ensure_all_certs() -> Result<bool> {
    let ca_cert = paths::ca_cert_path()?;
    let ca_key = paths::ca_key_path()?;
    let server_cert = paths::server_cert_path()?;
    let server_key = paths::server_key_path()?;

    let ca_exists = ca_cert.exists() && ca_key.exists();
    let server_exists = server_cert.exists() && server_key.exists();

    if ca_exists && server_exists {
        return Ok(false);
    }

    if ca_exists {
        log::info!("[PKI] Server certificate missing, regenerating all certificates");
    }

    fs::create_dir_all(paths::pki_dir()?)?;

    let (ca_params, ca_key_pair) = generate_ca(&ca_cert, &ca_key)?;
    generate_server_cert(&ca_params, &ca_key_pair, &server_cert, &server_key)?;

    Ok(true)
}

/// Generates and saves the root CA certificate.
/// Returns the CA params and keypair for signing other certificates.
fn generate_ca(cert_path: &Path, key_path: &Path) -> Result<(CertificateParams, rcgen::KeyPair)> {
    let key_pair = rcgen::KeyPair::generate().map_err(|e| pki_error("CA key generation", e))?;

    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, super::CA_NAME);
    dn.push(DnType::OrganizationName, "Spin");

    let mut params = CertificateParams::default();
    params.distinguished_name = dn;
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
    params.not_before = OffsetDateTime::now_utc();
    params.not_after = OffsetDateTime::now_utc() + Duration::days(CA_VALIDITY_DAYS);

    let cert = params
        .self_signed(&key_pair)
        .map_err(|e| pki_error("CA certificate generation", e))?;

    write_cert_and_key(cert_path, &cert.pem(), key_path, &key_pair.serialize_pem())?;
    log::info!(
        "[PKI] Generated root CA certificate: {}",
        cert_path.display()
    );

    Ok((params, key_pair))
}

/// Generates and saves server certificate signed by the CA.
fn generate_server_cert(
    ca_params: &CertificateParams,
    ca_key_pair: &rcgen::KeyPair,
    cert_path: &Path,
    key_path: &Path,
) -> Result<()> {
    let key_pair = rcgen::KeyPair::generate().map_err(|e| pki_error("Server key generation", e))?;

    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, "*.dev.localhost");
    dn.push(DnType::OrganizationName, "Spin");

    let mut params = CertificateParams::default();
    params.distinguished_name = dn;
    params.is_ca = IsCa::NoCa;
    params.key_usages = vec![
        KeyUsagePurpose::DigitalSignature,
        KeyUsagePurpose::KeyEncipherment,
    ];
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    params.subject_alt_names = vec![dns_san("*.dev.localhost")?, dns_san("dev.localhost")?];
    params.not_before = OffsetDateTime::now_utc();
    params.not_after = OffsetDateTime::now_utc() + Duration::days(SERVER_VALIDITY_DAYS);

    let issuer = Issuer::from_params(ca_params, ca_key_pair);
    let cert = params
        .signed_by(&key_pair, &issuer)
        .map_err(|e| pki_error("Server cert signing", e))?;

    write_cert_and_key(cert_path, &cert.pem(), key_path, &key_pair.serialize_pem())?;
    log::info!(
        "[PKI] Generated server certificate: {}",
        cert_path.display()
    );

    Ok(())
}
