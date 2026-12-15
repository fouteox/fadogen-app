//! macOS trust store integration using Security Framework.

use super::{CA_NAME, pem_to_der};
use crate::domain::services::error::{Result, ServiceError};
use security_framework::certificate::SecCertificate;
use security_framework::item::{
    AddRef, ItemAddOptions, ItemAddValue, ItemClass, ItemSearchOptions, Location, Reference,
    SearchResult,
};
use security_framework::os::macos::keychain::SecKeychain;
use security_framework::trust_settings::{Domain, TrustSettings};
use security_framework_sys::base::{errSecDuplicateItem, errSecItemNotFound};
use std::path::Path;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RootTrustSettings {
    Unconstrained,
    Constrained,
}

fn pki_error(context: &str, error: impl std::fmt::Display) -> ServiceError {
    ServiceError::Pki(format!("{context}: {error}"))
}

fn load_cert(path: &Path) -> Result<SecCertificate> {
    let pem = std::fs::read_to_string(path)?;
    let der = pem_to_der(&pem)?;
    SecCertificate::from_der(&der).map_err(|error| pki_error("Invalid certificate", error))
}

fn is_unconstrained_root(setting: Option<RootTrustSettings>) -> bool {
    matches!(setting, Some(RootTrustSettings::Unconstrained))
}

fn trust_state_is_ready(is_in_login_keychain: bool, user: Option<RootTrustSettings>) -> bool {
    is_in_login_keychain && is_unconstrained_root(user)
}

/// The TLS aggregate cannot distinguish an unrestricted root from a root
/// trusted for a single policy. Read the user domain in Apple's export format.
fn trust_setting(cert: &SecCertificate) -> Result<Option<RootTrustSettings>> {
    use sha1::{Digest, Sha1};
    use std::os::unix::fs::PermissionsExt;

    let der = cert.to_der();
    let mut roots = TrustSettings::new(Domain::User)
        .iter()
        .map_err(|error| pki_error("Cannot list user trust settings", error))?;
    if !roots.any(|candidate| candidate.to_der() == der) {
        return Ok(None);
    }

    let directory = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()?;
    let path = directory.path().join("trust.plist");
    let output = std::process::Command::new("/usr/bin/security")
        .arg("trust-settings-export")
        .arg(&path)
        .output()?;
    if !output.status.success() {
        return Err(pki_error(
            "Cannot export user trust settings",
            output.status,
        ));
    }
    let export = plist::Value::from_file(path)
        .map_err(|error| pki_error("Cannot decode user trust settings", error))?;
    // TrustSettingsSchema.h keys records by uppercase SHA-1. Identity was
    // checked above using the entire certificate, independent of this index.
    let key = hex::encode_upper(Sha1::digest(&der));
    exported_setting(&export, &key)
}

fn exported_setting(export: &plist::Value, key: &str) -> Result<Option<RootTrustSettings>> {
    let invalid = || ServiceError::Pki("Invalid macOS user trust settings".to_owned());
    let root = export.as_dictionary().ok_or_else(invalid)?;
    let records = root
        .get("trustList")
        .and_then(plist::Value::as_dictionary)
        .ok_or_else(invalid)?;
    let Some(record) = records.get(key) else {
        return Ok(None);
    };
    let record = record.as_dictionary().ok_or_else(invalid)?;
    // Apple defines an omitted or empty array as trust for every use.
    match record.get("trustSettings") {
        None => Ok(Some(RootTrustSettings::Unconstrained)),
        Some(plist::Value::Array(settings)) if settings.is_empty() => {
            Ok(Some(RootTrustSettings::Unconstrained))
        }
        Some(plist::Value::Array(_)) => Ok(Some(RootTrustSettings::Constrained)),
        Some(_) => Err(invalid()),
    }
}

fn find_certificate_in_keychain(
    cert: &SecCertificate,
    keychain: &SecKeychain,
) -> Result<Option<SecCertificate>> {
    let serial = cert
        .serial_number_bytes()
        .map_err(|error| pki_error("Cannot read certificate serial number", error))?;
    let results = match ItemSearchOptions::new()
        .keychains(std::slice::from_ref(keychain))
        .class(ItemClass::certificate())
        .serial_number(&serial)
        .load_refs(true)
        .limit(10)
        .search()
    {
        Ok(results) => results,
        Err(error) if error.code() == errSecItemNotFound => return Ok(None),
        Err(error) => return Err(pki_error("Cannot search macOS keychain", error)),
    };

    let target_der = cert.to_der();
    Ok(results.into_iter().find_map(|result| match result {
        SearchResult::Ref(Reference::Certificate(candidate))
            if candidate.to_der() == target_der =>
        {
            Some(candidate)
        }
        _ => None,
    }))
}

fn login_keychain() -> Result<SecKeychain> {
    SecKeychain::default().map_err(|error| pki_error("Cannot open macOS login keychain", error))
}

fn is_in_login_keychain(cert: &SecCertificate) -> Result<bool> {
    Ok(find_certificate_in_keychain(cert, &login_keychain()?)?.is_some())
}

fn ensure_in_login_keychain(cert: &SecCertificate) -> Result<()> {
    if is_in_login_keychain(cert)? {
        return Ok(());
    }

    let mut options = ItemAddOptions::new(ItemAddValue::Ref(AddRef::Certificate(cert.clone())));
    options
        .set_location(Location::DefaultFileKeychain)
        .set_label(CA_NAME);

    match options.add() {
        Ok(()) => {}
        Err(error) if error.code() == errSecDuplicateItem => {}
        Err(error) => {
            return Err(pki_error(
                "Cannot add certificate to the macOS login keychain",
                error,
            ));
        }
    }

    if is_in_login_keychain(cert)? {
        Ok(())
    } else {
        Err(ServiceError::Pki(
            "macOS did not persist the certificate in the login keychain".to_string(),
        ))
    }
}

/// Checks whether this exact root is effectively trusted by macOS.
pub fn is_trusted(path: &Path) -> Result<bool> {
    let cert = load_cert(path)?;
    let is_in_login_keychain = is_in_login_keychain(&cert)?;
    let user = trust_setting(&cert)?;
    Ok(trust_state_is_ready(is_in_login_keychain, user))
}

#[cfg(not(feature = "webdriver"))]
fn install_unconstrained_user_trust(cert: &SecCertificate) -> Result<()> {
    TrustSettings::new(Domain::User)
        .set_trust_settings_always(cert)
        .map_err(|error| pki_error("Cannot configure macOS root trust", error))
}

/// Stores the root in the login keychain, then trusts it in the User domain.
/// The trust update triggers macOS native authorization.
pub fn install(path: &Path) -> Result<()> {
    let cert = load_cert(path)?;
    ensure_in_login_keychain(&cert)?;
    trust_in_user_domain(&cert, path)
}

#[cfg(not(feature = "webdriver"))]
fn trust_in_user_domain(cert: &SecCertificate, path: &Path) -> Result<()> {
    let user = trust_setting(cert)?;
    if !is_unconstrained_root(user) {
        install_unconstrained_user_trust(cert)?;
    }

    if !is_trusted(path)? {
        return Err(ServiceError::Pki(
            "macOS did not apply unconstrained root trust after installation".to_string(),
        ));
    }

    log::info!("[PKI] Certificate installed with unconstrained macOS user trust");
    Ok(())
}

/// The end-to-end suite runs on a hosted macOS runner whose session owner
/// holds a SecureToken: its password is neither published nor resettable,
/// and the trust-settings right is hardcoded to that owner, so the
/// authorization SecTrustSettingsSetTrustSettings raises cannot be answered.
/// The webdriver build therefore stops at the login keychain and leaves the
/// User-domain trust alone, so the first-launch flow proceeds and the
/// WKWebView screens are captured. The root is then not trusted: the suite
/// asserts that the app reports it as still needing installation, so this
/// gap stays visible rather than passing as a trusted root. The macOS trust
/// itself has no end-to-end proof; the Linux and Windows suites drive their
/// real OS trust under this same feature. A shipped build never carries the
/// feature, src-tauri/src/app/mod.rs refusing it out of debug.
#[cfg(feature = "webdriver")]
fn trust_in_user_domain(_cert: &SecCertificate, _path: &Path) -> Result<()> {
    log::warn!(
        "[PKI] webdriver build: leaving the macOS user-domain trust to a real user, \
         the runner cannot answer its prompt"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{RootTrustSettings, is_unconstrained_root, trust_state_is_ready};

    #[test]
    fn user_export_distinguishes_missing_empty_constrained_and_invalid_records() {
        use plist::{Dictionary, Value};
        let classify = |settings: Option<Value>| {
            let mut record = Dictionary::new();
            if let Some(value) = settings {
                record.insert("trustSettings".into(), value);
            }
            let mut records = Dictionary::new();
            records.insert("ABC".into(), Value::Dictionary(record));
            let mut root = Dictionary::new();
            root.insert("trustList".into(), Value::Dictionary(records));
            let export = Value::Dictionary(root);
            assert_eq!(super::exported_setting(&export, "DEF").unwrap(), None);
            super::exported_setting(&export, "ABC")
        };
        let unrestricted = Some(RootTrustSettings::Unconstrained);
        assert_eq!(classify(None).unwrap(), unrestricted);
        assert_eq!(classify(Some(Value::Array(vec![]))).unwrap(), unrestricted);
        let policy = Value::Dictionary(Dictionary::new());
        assert_eq!(
            classify(Some(Value::Array(vec![policy]))).unwrap(),
            Some(RootTrustSettings::Constrained)
        );
        assert!(classify(Some(Value::Boolean(true))).is_err());
    }

    #[test]
    fn accepts_unconstrained_root_trust() {
        assert!(is_unconstrained_root(Some(
            RootTrustSettings::Unconstrained
        )));
    }

    #[test]
    fn rejects_missing_or_constrained_trust_settings() {
        assert!(!is_unconstrained_root(None));
        assert!(!is_unconstrained_root(Some(RootTrustSettings::Constrained)));
    }

    #[test]
    fn readiness_requires_the_exact_certificate_in_the_login_keychain() {
        let user = Some(RootTrustSettings::Unconstrained);

        assert!(!trust_state_is_ready(false, user));
        assert!(trust_state_is_ready(true, user));
    }

    #[test]
    fn constrained_user_trust_is_not_browser_ready() {
        assert!(!trust_state_is_ready(
            true,
            Some(RootTrustSettings::Constrained)
        ));
    }
}
