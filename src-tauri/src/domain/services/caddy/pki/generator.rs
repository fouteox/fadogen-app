//! PKI certificate generation using rcgen.
//!
//! Generates a self-signed root CA certificate and a wildcard server certificate
//! for local HTTPS development.

use crate::domain::services::error::{Result, ServiceError};
use crate::infra::paths;
use crate::shared::constants::pki::{CA_VALIDITY_DAYS, SERVER_RENEWAL_DAYS, SERVER_VALIDITY_DAYS};
use rcgen::string::Ia5String;
use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, IsCa,
    Issuer, KeyUsagePurpose, SanType,
};
use std::fs;
use std::path::{Path, PathBuf};
use time::{Duration, OffsetDateTime};

struct CertificatePaths {
    ca_cert: PathBuf,
    ca_key: PathBuf,
    server_cert: PathBuf,
    server_key: PathBuf,
}

impl CertificatePaths {
    fn resolve() -> Result<Self> {
        Ok(Self {
            ca_cert: paths::ca_cert_path()?,
            ca_key: paths::ca_key_path()?,
            server_cert: paths::server_cert_path()?,
            server_key: paths::server_key_path()?,
        })
    }

    #[cfg(test)]
    fn in_dir(dir: &Path) -> Self {
        Self {
            ca_cert: dir.join("root.crt"),
            ca_key: dir.join("root.key"),
            server_cert: dir.join("server.crt"),
            server_key: dir.join("server.key"),
        }
    }
}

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

/// Ensures all PKI certificates exist (CA + server wildcard), and issues the
/// server one again when [`server_cert_is_current`] refuses it.
/// Returns true if CA was newly generated (needs trust store installation).
pub fn ensure_all_certs() -> Result<bool> {
    ensure_all_certs_at(&CertificatePaths::resolve()?)
}

fn ensure_all_certs_at(paths: &CertificatePaths) -> Result<bool> {
    let ca_exists = paths.ca_cert.exists() && paths.ca_key.exists();

    if ca_exists && paths.server_key.exists() && server_cert_is_current(&paths.server_cert) {
        return Ok(false);
    }

    if ca_exists {
        log::info!("[PKI] Issuing the server certificate with the existing CA");
        let issuer = load_issuer(&paths.ca_cert, &paths.ca_key)?;
        generate_server_cert(&issuer, &paths.server_cert, &paths.server_key)?;
        return Ok(false);
    }

    let pki_dir = paths
        .ca_cert
        .parent()
        .ok_or_else(|| ServiceError::Pki("Invalid PKI directory".to_string()))?;
    fs::create_dir_all(pki_dir)?;

    let issuer = generate_ca(&paths.ca_cert, &paths.ca_key)?;
    generate_server_cert(&issuer, &paths.server_cert, &paths.server_key)?;

    Ok(true)
}

/// Whether the server certificate can be served as it is: it covers
/// `localhost`, and it stays valid for [`SERVER_RENEWAL_DAYS`]. The Proxy local
/// and Vite both serve it, and nothing else renews it.
fn server_cert_is_current(path: &Path) -> bool {
    use x509_parser::prelude::{GeneralName, parse_x509_pem};
    let Ok(bytes) = fs::read(path) else {
        return false;
    };
    let Ok((_, pem)) = parse_x509_pem(&bytes) else {
        return false;
    };
    let Ok(cert) = pem.parse_x509() else {
        return false;
    };
    let covers_localhost = cert
        .subject_alternative_name()
        .ok()
        .flatten()
        .is_some_and(|names| {
            names
                .value
                .general_names
                .contains(&GeneralName::DNSName("localhost"))
        });
    let renewal = OffsetDateTime::now_utc() + Duration::days(SERVER_RENEWAL_DAYS);
    covers_localhost && cert.validity().not_after.to_datetime() > renewal
}

/// Generates and saves the root CA certificate.
/// Returns an issuer backed by the generated CA for signing leaf certificates.
fn generate_ca(cert_path: &Path, key_path: &Path) -> Result<Issuer<'static, rcgen::KeyPair>> {
    let key_pair = rcgen::KeyPair::generate().map_err(|e| pki_error("CA key generation", e))?;

    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, super::CA_NAME);
    dn.push(DnType::OrganizationName, "Fadogen");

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

    Ok(Issuer::new(params, key_pair))
}

fn load_issuer(cert_path: &Path, key_path: &Path) -> Result<Issuer<'static, rcgen::KeyPair>> {
    let cert_pem = fs::read_to_string(cert_path)?;
    let key_pem = fs::read_to_string(key_path)?;
    let key_pair =
        rcgen::KeyPair::from_pem(&key_pem).map_err(|e| pki_error("CA key parsing", e))?;
    Issuer::from_ca_cert_pem(&cert_pem, key_pair)
        .map_err(|e| pki_error("CA certificate parsing", e))
}

/// Generates and saves server certificate signed by the CA.
fn generate_server_cert(
    issuer: &Issuer<'_, rcgen::KeyPair>,
    cert_path: &Path,
    key_path: &Path,
) -> Result<()> {
    generate_leaf(
        issuer,
        cert_path,
        key_path,
        "*.dev.localhost",
        vec![
            dns_san("*.dev.localhost")?,
            dns_san("dev.localhost")?,
            // Vite of a Laravel project publishes its assets on this host.
            dns_san("localhost")?,
        ],
    )
}

pub(crate) fn vite_certificate(
    project: &crate::domain::projects::Project,
) -> Result<(PathBuf, PathBuf)> {
    let slug = super::super::caddyfile::project_hostname_slug(project);
    vite_certificate_at(&CertificatePaths::resolve()?, &slug)
}

fn vite_certificate_at(paths: &CertificatePaths, slug: &str) -> Result<(PathBuf, PathBuf)> {
    if super::super::sanitize_hostname(slug) != slug {
        return Err(ServiceError::InvalidInput(
            "Invalid Vite project hostname".into(),
        ));
    }
    let dir = paths.ca_cert.with_file_name("vite").join(slug);
    fs::create_dir_all(&dir)?;
    let cert = dir.join("server.crt");
    let key = dir.join("server.key");
    let host = format!("{slug}.dev.localhost");
    let issuer = load_issuer(&paths.ca_cert, &paths.ca_key)?;
    generate_leaf(
        &issuer,
        &cert,
        &key,
        &host,
        vec![
            dns_san(&host)?,
            dns_san("localhost")?,
            SanType::IpAddress(std::net::Ipv4Addr::LOCALHOST.into()),
            SanType::IpAddress(std::net::Ipv6Addr::LOCALHOST.into()),
        ],
    )?;
    Ok((cert, key))
}

fn generate_leaf(
    issuer: &Issuer<'_, rcgen::KeyPair>,
    cert_path: &Path,
    key_path: &Path,
    host: &str,
    names: Vec<SanType>,
) -> Result<()> {
    let key_pair = rcgen::KeyPair::generate().map_err(|e| pki_error("Server key generation", e))?;

    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, host);
    dn.push(DnType::OrganizationName, "Fadogen");

    let mut params = CertificateParams::default();
    params.distinguished_name = dn;
    params.is_ca = IsCa::NoCa;
    params.key_usages = vec![
        KeyUsagePurpose::DigitalSignature,
        KeyUsagePurpose::KeyEncipherment,
    ];
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    params.subject_alt_names = names;
    params.not_before = OffsetDateTime::now_utc();
    params.not_after = OffsetDateTime::now_utc() + Duration::days(SERVER_VALIDITY_DAYS);

    let cert = params
        .signed_by(&key_pair, issuer)
        .map_err(|e| pki_error("Server cert signing", e))?;

    write_cert_and_key(cert_path, &cert.pem(), key_path, &key_pair.serialize_pem())?;
    log::info!("[PKI] Generated server certificate");

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{CertificatePaths, ensure_all_certs_at};
    use std::fs;

    #[test]
    #[ignore = "Creates the private test CA and Vite leaf for the hosted WebKit bench"]
    fn vite_webkit_certificates() {
        let root = std::env::var_os("VITE_BENCH_PKI").unwrap();
        let paths = CertificatePaths::in_dir(std::path::Path::new(&root));
        ensure_all_certs_at(&paths).unwrap();
        super::vite_certificate_at(&paths, "shop").unwrap();
    }

    #[test]
    fn vite_gets_a_dedicated_leaf_covering_the_project_and_both_loopbacks() {
        use x509_parser::prelude::*;
        let dir = tempfile::tempdir().unwrap();
        let paths = CertificatePaths::in_dir(dir.path());
        ensure_all_certs_at(&paths).unwrap();
        let wildcard = fs::read(&paths.server_cert).unwrap();
        let (cert, key) = super::vite_certificate_at(&paths, "shop").unwrap();
        let bytes = fs::read(cert).unwrap();
        let (_, pem) = parse_x509_pem(&bytes).unwrap();
        let (_, leaf) = parse_x509_certificate(&pem.contents).unwrap();
        let names = &leaf
            .subject_alternative_name()
            .unwrap()
            .unwrap()
            .value
            .general_names;
        assert!(names.contains(&GeneralName::DNSName("shop.dev.localhost")));
        assert!(names.contains(&GeneralName::DNSName("localhost")));
        assert!(names.contains(&GeneralName::IPAddress(&[127, 0, 0, 1])));
        assert!(names.contains(&GeneralName::IPAddress(
            &std::net::Ipv6Addr::LOCALHOST.octets()
        )));
        assert_eq!(names.len(), 4);
        assert!(fs::read(key).unwrap() != fs::read(&paths.server_key).unwrap());
        assert_eq!(wildcard, fs::read(&paths.server_cert).unwrap());
        assert!(super::vite_certificate_at(&paths, "../unsafe").is_err());
    }

    #[test]
    fn the_server_certificate_covers_vite_on_localhost() {
        use x509_parser::prelude::*;
        let dir = tempfile::tempdir().unwrap();
        let paths = CertificatePaths::in_dir(dir.path());
        ensure_all_certs_at(&paths).unwrap();
        let bytes = fs::read(&paths.server_cert).unwrap();
        let (_, pem) = parse_x509_pem(&bytes).unwrap();
        let (_, leaf) = parse_x509_certificate(&pem.contents).unwrap();
        let names = &leaf
            .subject_alternative_name()
            .unwrap()
            .unwrap()
            .value
            .general_names;
        for name in ["*.dev.localhost", "dev.localhost", "localhost"] {
            assert!(names.contains(&GeneralName::DNSName(name)), "{name}");
        }
    }

    /// A server certificate for `names`, valid for `days`, in place of the one
    /// of `paths`.
    fn replace_server_cert(paths: &CertificatePaths, names: &[&str], days: i64) {
        let issuer = super::load_issuer(&paths.ca_cert, &paths.ca_key).unwrap();
        let key = rcgen::KeyPair::generate().unwrap();
        let names: Vec<String> = names.iter().map(|name| name.to_string()).collect();
        let mut params = rcgen::CertificateParams::new(names).unwrap();
        params.not_after = time::OffsetDateTime::now_utc() + time::Duration::days(days);
        let cert = params.signed_by(&key, &issuer).unwrap();
        fs::write(&paths.server_cert, cert.pem()).unwrap();
        fs::write(&paths.server_key, key.serialize_pem()).unwrap();
    }

    #[test]
    fn a_server_certificate_that_cannot_serve_every_site_is_issued_again() {
        let dir = tempfile::tempdir().unwrap();
        let paths = CertificatePaths::in_dir(dir.path());
        ensure_all_certs_at(&paths).unwrap();
        let ca = fs::read(&paths.ca_cert).unwrap();
        for (names, days, kept) in [
            (&["*.dev.localhost", "localhost"][..], 31, true),
            (&["*.dev.localhost", "localhost"][..], 29, false),
            (&["*.dev.localhost", "dev.localhost"][..], 300, false),
        ] {
            replace_server_cert(&paths, names, days);
            let before = fs::read(&paths.server_cert).unwrap();
            assert!(!ensure_all_certs_at(&paths).unwrap());
            let after = fs::read(&paths.server_cert).unwrap();
            assert_eq!(before == after, kept, "{names:?} {days}");
        }
        assert_eq!(ca, fs::read(&paths.ca_cert).unwrap());
    }

    #[test]
    fn restores_missing_server_certificate_without_rotating_ca() {
        let temp = tempfile::tempdir().expect("temp directory");
        let paths = CertificatePaths::in_dir(temp.path());

        assert!(ensure_all_certs_at(&paths).expect("initial certificate generation"));
        let original_ca_cert = fs::read(&paths.ca_cert).expect("root certificate");
        let original_ca_key = fs::read(&paths.ca_key).expect("root private key");

        fs::remove_file(&paths.server_cert).expect("remove server certificate");

        assert!(!ensure_all_certs_at(&paths).expect("server certificate restoration"));
        assert_eq!(
            fs::read(&paths.ca_cert).expect("preserved root certificate"),
            original_ca_cert
        );
        assert_eq!(
            fs::read(&paths.ca_key).expect("preserved root private key"),
            original_ca_key
        );
        assert!(paths.server_cert.exists());
        assert!(paths.server_key.exists());
    }

    #[test]
    fn incomplete_ca_regenerates_the_entire_certificate_set() {
        let temp = tempfile::tempdir().expect("temp directory");
        let paths = CertificatePaths::in_dir(temp.path());

        assert!(ensure_all_certs_at(&paths).expect("initial certificate generation"));
        let original_ca_cert = fs::read(&paths.ca_cert).expect("root certificate");
        fs::remove_file(&paths.ca_key).expect("remove root private key");

        assert!(ensure_all_certs_at(&paths).expect("certificate set regeneration"));
        assert_ne!(
            fs::read(&paths.ca_cert).expect("replacement root certificate"),
            original_ca_cert
        );
        assert!(paths.ca_key.exists());
        assert!(paths.server_cert.exists());
        assert!(paths.server_key.exists());
    }

    #[test]
    fn complete_certificate_set_is_left_unchanged() {
        let temp = tempfile::tempdir().expect("temp directory");
        let paths = CertificatePaths::in_dir(temp.path());

        assert!(ensure_all_certs_at(&paths).expect("initial certificate generation"));
        let original_files = [
            fs::read(&paths.ca_cert).expect("root certificate"),
            fs::read(&paths.ca_key).expect("root private key"),
            fs::read(&paths.server_cert).expect("server certificate"),
            fs::read(&paths.server_key).expect("server private key"),
        ];

        assert!(!ensure_all_certs_at(&paths).expect("idempotent certificate check"));
        assert_eq!(
            [
                fs::read(&paths.ca_cert).expect("root certificate"),
                fs::read(&paths.ca_key).expect("root private key"),
                fs::read(&paths.server_cert).expect("server certificate"),
                fs::read(&paths.server_key).expect("server private key"),
            ],
            original_files
        );
    }
}
