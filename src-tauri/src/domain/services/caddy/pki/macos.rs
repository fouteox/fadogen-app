//! macOS trust store integration using the native Security Framework.
//!
//! Uses the Swift approach for macOS 15+ (Sequoia) compatibility:
//! 1. `SecCertificateAddToKeychain` with `nil` to add to login keychain (no admin privileges)
//! 2. `SecTrustSettingsSetTrustSettings` with trust settings dictionary to trigger auth dialog

use super::{pem_to_der, CA_NAME};
use crate::error::{AppError, Result};
use core_foundation::array::kCFTypeArrayCallBacks;
use core_foundation::base::{kCFAllocatorDefault, CFRelease, TCFType};
use core_foundation::dictionary::{
    kCFTypeDictionaryKeyCallBacks, kCFTypeDictionaryValueCallBacks, CFDictionaryCreate,
};
use core_foundation::number::CFNumber;
use core_foundation::string::CFString;
use core_foundation::array::CFArrayCreate;
use security_framework::certificate::SecCertificate;
use security_framework::item::{ItemClass, ItemSearchOptions, Reference, SearchResult};
use security_framework_sys::base::errSecSuccess;
use security_framework_sys::policy::{SecPolicyCreateBasicX509, SecPolicyCreateSSL};
use security_framework_sys::trust_settings::{
    kSecTrustSettingsDomainAdmin, kSecTrustSettingsResultTrustRoot,
    SecTrustSettingsCopyTrustSettings, SecTrustSettingsSetTrustSettings,
};
use std::path::Path;
use std::process::Command;
use std::ptr;

// OSStatus error codes from Security framework
const ERR_SEC_AUTH_FAILED: i32 = -25293;
const ERR_SEC_INTERACTION_NOT_ALLOWED: i32 = -25308;

/// Loads a certificate from a PEM file.
fn load_cert(path: &Path) -> Result<SecCertificate> {
    let pem = std::fs::read_to_string(path)?;
    let der = pem_to_der(&pem)?;
    SecCertificate::from_der(&der)
        .map_err(|e| AppError::Pki(format!("Invalid certificate: {}", e)))
}

/// Checks if the certificate is trusted in the admin domain.
pub fn is_trusted(path: &Path) -> Result<bool> {
    let cert = load_cert(path)?;

    // SAFETY: SecTrustSettingsCopyTrustSettings is a valid Security framework function.
    // We pass valid pointers and handle the returned CFArray correctly.
    let status = unsafe {
        let mut trust_settings: *mut std::ffi::c_void = ptr::null_mut();
        let status = SecTrustSettingsCopyTrustSettings(
            cert.as_concrete_TypeRef(),
            kSecTrustSettingsDomainAdmin,
            &mut trust_settings as *mut _ as *mut _,
        );

        if !trust_settings.is_null() {
            CFRelease(trust_settings);
        }

        status
    };

    Ok(status == errSecSuccess)
}

/// Removes any existing certificates with the CA label from the login keychain.
fn remove_from_login_keychain() {
    let search = ItemSearchOptions::new()
        .class(ItemClass::certificate())
        .label(CA_NAME)
        .limit(100)
        .load_refs(true)
        .search();

    let Ok(results) = search else { return };

    for result in results {
        if let SearchResult::Ref(Reference::Certificate(cert)) = result {
            let _ = cert.delete();
        }
    }
}

/// Removes the certificate from the System keychain.
/// Silently fails if not present or insufficient permissions.
fn remove_from_system_keychain(path: &Path) {
    let _ = Command::new("security")
        .args(["remove-trusted-cert", "-d"])
        .arg(path)
        .output();
}

/// Creates a trust settings dictionary for a given policy.
unsafe fn create_trust_dict(
    policy: *const std::ffi::c_void,
    key_policy: &CFString,
    key_result: &CFString,
    result_value: &CFNumber,
) -> *const std::ffi::c_void {
    let keys: [*const std::ffi::c_void; 2] = [
        key_policy.as_concrete_TypeRef().cast(),
        key_result.as_concrete_TypeRef().cast(),
    ];
    let values: [*const std::ffi::c_void; 2] =
        [policy, result_value.as_concrete_TypeRef().cast()];

    CFDictionaryCreate(
        kCFAllocatorDefault,
        keys.as_ptr(),
        values.as_ptr(),
        2,
        &kCFTypeDictionaryKeyCallBacks,
        &kCFTypeDictionaryValueCallBacks,
    )
    .cast()
}

/// Builds trust settings array with SSL and X509 Basic policies.
/// Returns a raw CFArrayRef that must be released by the caller.
fn build_trust_settings_array() -> *const std::ffi::c_void {
    let key_policy = CFString::new("kSecTrustSettingsPolicy");
    let key_result = CFString::new("kSecTrustSettingsResult");
    let result_value = CFNumber::from(kSecTrustSettingsResultTrustRoot as i32);

    // SAFETY: SecPolicyCreateSSL and SecPolicyCreateBasicX509 are valid Security framework functions.
    let ssl_policy = unsafe { SecPolicyCreateSSL(0, ptr::null()) };
    let basic_policy = unsafe { SecPolicyCreateBasicX509() };

    // SAFETY: Creating dictionaries with valid CF types
    let ssl_dict = unsafe {
        create_trust_dict(
            ssl_policy.cast(),
            &key_policy,
            &key_result,
            &result_value,
        )
    };
    let basic_dict = unsafe {
        create_trust_dict(
            basic_policy.cast(),
            &key_policy,
            &key_result,
            &result_value,
        )
    };

    // Create array of dictionaries
    let dicts: [*const std::ffi::c_void; 2] = [ssl_dict, basic_dict];

    // SAFETY: CFArrayCreate with valid parameters
    let array = unsafe {
        CFArrayCreate(
            kCFAllocatorDefault,
            dicts.as_ptr(),
            2,
            &kCFTypeArrayCallBacks,
        )
    };

    // Release intermediate objects (array retains them)
    unsafe {
        CFRelease(ssl_policy.cast());
        CFRelease(basic_policy.cast());
        CFRelease(ssl_dict);
        CFRelease(basic_dict);
    }

    array.cast()
}

/// Installs the certificate into the login keychain with trust settings.
///
/// Uses the native Security Framework for macOS 15+ (Sequoia) compatibility:
/// 1. Add certificate via `SecCertificateAddToKeychain` with nil (login keychain)
/// 2. Set trust settings via `SecTrustSettingsSetTrustSettings` with proper policy dictionaries
///
/// The `SecTrustSettingsSetTrustSettings` call with `.admin` domain triggers
/// the native macOS authentication dialog for admin permissions.
pub fn install(path: &Path) -> Result<()> {
    remove_from_login_keychain();
    remove_from_system_keychain(path);

    let cert = load_cert(path)?;

    // Note: We don't manually add to keychain - SecTrustSettingsSetTrustSettings
    // with admin domain automatically adds to System keychain

    let trust_settings = build_trust_settings_array();

    // SAFETY: SecTrustSettingsSetTrustSettings is a valid Security framework function.
    let status = unsafe {
        SecTrustSettingsSetTrustSettings(
            cert.as_concrete_TypeRef(),
            kSecTrustSettingsDomainAdmin,
            trust_settings,
        )
    };

    // SAFETY: trust_settings was created by CFArrayCreate and must be released.
    unsafe { CFRelease(trust_settings) };

    if status != errSecSuccess {
        let error_msg = match status {
            ERR_SEC_AUTH_FAILED => {
                log::warn!("[PKI] User cancelled authorization dialog");
                "User cancelled authorization dialog".to_string()
            }
            ERR_SEC_INTERACTION_NOT_ALLOWED => {
                log::error!("[PKI] Authorization interaction not allowed (headless mode?)");
                "Authorization interaction not allowed".to_string()
            }
            _ => {
                log::error!("[PKI] SecTrustSettingsSetTrustSettings failed: OSStatus {}", status);
                format!("SecTrustSettingsSetTrustSettings failed: OSStatus {}", status)
            }
        };
        return Err(AppError::Pki(error_msg));
    }

    log::info!("[PKI] Certificate installed with trust settings successfully");
    Ok(())
}
