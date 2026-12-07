//! macOS trust store integration using Security Framework.

use super::{CA_NAME, pem_to_der};
use crate::domain::services::error::{Result, ServiceError};
use core_foundation::array::{CFArray, CFArrayRef};
use core_foundation::base::{CFType, TCFType};
use security_framework::certificate::SecCertificate;
use security_framework::item::{
    AddRef, ItemAddOptions, ItemAddValue, ItemClass, ItemSearchOptions, Location, Reference,
    SearchResult,
};
use security_framework::os::macos::keychain::SecKeychain;
use security_framework::trust_settings::Domain;
use security_framework_sys::base::{errSecDuplicateItem, errSecItemNotFound, errSecSuccess};
use security_framework_sys::trust_settings::SecTrustSettingsCopyTrustSettings;
// The trust write is left out of the webdriver build, which cannot answer its
// prompt on a hosted runner, so its symbols would be unused there.
#[cfg(not(feature = "webdriver"))]
use security_framework_sys::trust_settings::{
    SecTrustSettingsSetTrustSettings, kSecTrustSettingsDomainUser,
};
use std::path::Path;
use std::ptr;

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

fn trust_setting(cert: &SecCertificate, domain: Domain) -> Result<Option<RootTrustSettings>> {
    let mut settings_ref: CFArrayRef = ptr::null();
    let status = unsafe {
        SecTrustSettingsCopyTrustSettings(
            cert.as_concrete_TypeRef(),
            domain.into(),
            &mut settings_ref,
        )
    };

    if status == errSecItemNotFound {
        return Ok(None);
    }
    if status != errSecSuccess {
        return Err(pki_error(
            "Cannot read macOS trust settings",
            security_framework::base::Error::from_code(status),
        ));
    }
    if settings_ref.is_null() {
        return Err(ServiceError::Pki(
            "macOS returned an empty trust settings reference".to_string(),
        ));
    }

    let settings = unsafe { CFArray::<CFType>::wrap_under_create_rule(settings_ref) };
    Ok(Some(if settings.is_empty() {
        RootTrustSettings::Unconstrained
    } else {
        RootTrustSettings::Constrained
    }))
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
    let user = trust_setting(&cert, Domain::User)?;
    Ok(trust_state_is_ready(is_in_login_keychain, user))
}

#[cfg(not(feature = "webdriver"))]
fn install_unconstrained_user_trust(cert: &SecCertificate) -> Result<()> {
    // SAFETY: `cert` remains valid for the duration of the call. Apple defines
    // a null trust-settings value as an empty array that always trusts a root.
    // Security.framework performs native user authorization and replaces this
    // certificate's User-domain trust settings atomically.
    let status = unsafe {
        SecTrustSettingsSetTrustSettings(
            cert.as_concrete_TypeRef(),
            kSecTrustSettingsDomainUser,
            ptr::null(),
        )
    };

    if status != errSecSuccess {
        return Err(pki_error(
            "Cannot configure macOS root trust",
            security_framework::base::Error::from_code(status),
        ));
    }

    Ok(())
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
    let user = trust_setting(cert, Domain::User)?;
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
