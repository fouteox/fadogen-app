//! The services the Service Control Manager of Windows reports running.

use std::io;
use windows_sys::Win32::Foundation::ERROR_MORE_DATA;
use windows_sys::Win32::System::Services::{
    CloseServiceHandle, ENUM_SERVICE_STATUS_PROCESSW, EnumServicesStatusExW, OpenSCManagerW,
    SC_ENUM_PROCESS_INFO, SC_MANAGER_ENUMERATE_SERVICE, SERVICE_ACTIVE, SERVICE_WIN32,
};

/// The PIDs and names of Win32 services running now, as the Service Control
/// Manager keys them: `W3SVC`, never a display name a locale translates.
pub fn running_services() -> io::Result<Vec<(u32, String)>> {
    running_services_into(8 * 1024)
}

/// [`running_services`], read into a buffer of `words` u64 first,
/// grown as the Service Control Manager asks.
fn running_services_into(words: usize) -> io::Result<Vec<(u32, String)>> {
    // SAFETY: both names are null, which asks for the active database of
    // this computer; the handle is closed below whatever the listing gives.
    let manager = unsafe {
        OpenSCManagerW(
            std::ptr::null(),
            std::ptr::null(),
            SC_MANAGER_ENUMERATE_SERVICE,
        )
    };
    if manager.is_null() {
        return Err(io::Error::last_os_error());
    }
    let names = list_running(manager, words);
    // SAFETY: `manager` is the open handle of OpenSCManagerW above.
    unsafe { CloseServiceHandle(manager) };
    names
}

fn list_running(manager: *mut std::ffi::c_void, words: usize) -> io::Result<Vec<(u32, String)>> {
    let entry_size = std::mem::size_of::<ENUM_SERVICE_STATUS_PROCESSW>();
    // u64 keeps the buffer aligned for the entries the call writes at its
    // start, their strings following them.
    let mut buffer: Vec<u64> = vec![0; words.max(1)];
    let mut resume = 0u32;
    let mut names = Vec::new();
    loop {
        let size = u32::try_from(buffer.len() * 8).unwrap_or(u32::MAX);
        let mut needed = 0u32;
        let mut returned = 0u32;
        // SAFETY: the buffer is `size` bytes long and writable; the counts
        // and the resume handle are valid for writes.
        let done = unsafe {
            EnumServicesStatusExW(
                manager,
                SC_ENUM_PROCESS_INFO,
                SERVICE_WIN32,
                SERVICE_ACTIVE,
                buffer.as_mut_ptr().cast(),
                size,
                &mut needed,
                &mut returned,
                &mut resume,
                std::ptr::null(),
            )
        } != 0;
        if !done {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(ERROR_MORE_DATA as i32) {
                return Err(error);
            }
        }
        let count = (returned as usize).min(buffer.len() * 8 / entry_size);
        // SAFETY: the call wrote `returned` entries at the start of the
        // buffer, each naming its service by a null-terminated UTF-16
        // string inside the same buffer.
        let entries = unsafe {
            std::slice::from_raw_parts(
                buffer.as_ptr().cast::<ENUM_SERVICE_STATUS_PROCESSW>(),
                count,
            )
        };
        for entry in entries {
            // SAFETY: see above, the name is null-terminated.
            names.push((entry.ServiceStatusProcess.dwProcessId, unsafe {
                wide_until_null(entry.lpServiceName)
            }));
        }
        if done {
            return Ok(names);
        }
        let wanted = (needed as usize).div_ceil(8);
        if wanted > buffer.len() {
            buffer.resize(wanted, 0);
        }
    }
}

/// The string a null-terminated UTF-16 pointer names.
///
/// # Safety
///
/// `text` points at readable UTF-16 units ending with a null unit.
unsafe fn wide_until_null(text: *const u16) -> String {
    let mut length = 0;
    // SAFETY: the caller guarantees a null unit ends the string.
    while unsafe { *text.add(length) } != 0 {
        length += 1;
    }
    // SAFETY: the `length` units before the null are readable.
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, length) })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RpcSs, the Remote Procedure Call service, runs on every Windows and
    /// cannot be stopped.
    fn holds_rpcss(names: &[(u32, String)]) -> bool {
        names
            .iter()
            .any(|(pid, name)| *pid != 0 && name.eq_ignore_ascii_case("RpcSs"))
    }

    #[test]
    fn the_listing_holds_a_service_every_windows_runs() {
        let names = running_services().expect("the running services");
        assert!(holds_rpcss(&names), "{names:?}");
    }

    #[test]
    fn a_buffer_too_small_grows_and_still_lists_every_service() {
        // Two words hold no entry: the first call answers ERROR_MORE_DATA.
        let names = running_services_into(2).expect("the running services");
        assert!(holds_rpcss(&names), "{names:?}");
        assert!(names.len() > 20, "{names:?}");
    }
}
