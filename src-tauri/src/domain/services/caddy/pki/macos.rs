//! macOS trust store integration using Security Framework.
//!
//! Installs CA certificates into the macOS Keychain and sets trust settings.

use super::pem_to_der;
use crate::error::{AppError, Result};
use core_foundation::base::TCFType;
use security_framework::certificate::SecCertificate;
use security_framework::item::{AddRef, ItemAddOptions, ItemAddValue, Location};
use security_framework_sys::base::errSecSuccess;
use security_framework_sys::trust_settings::{
    kSecTrustSettingsDomainAdmin, SecTrustSettingsCopyTrustSettings,
    SecTrustSettingsSetTrustSettings,
};
use std::path::Path;
use std::ptr;

/// macOS Security Framework error code for user cancellation.
const ERR_SEC_USER_CANCELED: i32 = -128;

/// Loads a certificate from a PEM file.
fn load_cert(path: &Path) -> Result<SecCertificate> {
    let pem = std::fs::read_to_string(path)?;
    let der = pem_to_der(&pem)?;
    SecCertificate::from_der(&der).map_err(|e| AppError::Pki(format!("Invalid certificate: {}", e)))
}


/// Checks if the certificate is trusted in the admin domain.
pub fn is_trusted(path: &Path) -> Result<bool> {
    let cert = load_cert(path)?;

    unsafe {
        let mut trust_settings: *mut std::ffi::c_void = ptr::null_mut();
        let status = SecTrustSettingsCopyTrustSettings(
            cert.as_concrete_TypeRef(),
            kSecTrustSettingsDomainAdmin,
            &mut trust_settings as *mut _ as *mut _,
        );

        // Clean up if we got a result
        if !trust_settings.is_null() {
            core_foundation::base::CFRelease(trust_settings);
        }

        Ok(status == errSecSuccess)
    }
}

/// Installs the certificate into the Keychain and sets trust settings.
/// This will trigger a system authorization dialog for admin permissions.
pub fn install(path: &Path) -> Result<()> {
    let cert = load_cert(path)?;

    // Add certificate to keychain using ItemAddOptions
    let add_result = ItemAddOptions::new(ItemAddValue::Ref(AddRef::Certificate(cert.clone())))
        .set_location(Location::DefaultFileKeychain)
        .add();

    // errSecDuplicateItem (-25299) is OK - certificate already in keychain
    if let Err(e) = add_result {
        let err_str = e.to_string();
        if !err_str.contains("-25299") && !err_str.contains("duplicate") {
            return Err(AppError::Pki(format!(
                "Failed to add certificate to keychain: {}",
                e
            )));
        }
    }

    // Set trust settings (triggers admin authorization dialog)
    unsafe {
        let status = SecTrustSettingsSetTrustSettings(
            cert.as_concrete_TypeRef(),
            kSecTrustSettingsDomainAdmin,
            ptr::null(), // Trust for all policies
        );

        if status != errSecSuccess {
            if status == ERR_SEC_USER_CANCELED {
                return Err(AppError::Pki(
                    "User cancelled authorization dialog".to_string(),
                ));
            }
            return Err(AppError::Pki(format!(
                "Failed to set trust settings (OSStatus: {})",
                status
            )));
        }
    }

    log::info!("[PKI] Certificate installed in macOS trust store");
    Ok(())
}
