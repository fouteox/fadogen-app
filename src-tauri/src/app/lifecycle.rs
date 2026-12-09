use crate::domain::services::core::process::stop_service;
use crate::domain::services::{
    caddy, cloudflared, datastore, garage, mailpit, php, reverb, typesense,
};
use crate::state::AppState;
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::Manager;

pub(crate) static SHUTTING_DOWN: AtomicBool = AtomicBool::new(false);

async fn shutdown_processes_async(app_handle: &tauri::AppHandle) {
    let state = app_handle.state::<AppState>();

    // The Octane watchers die with the app: their pods keep running in the
    // Machine, but no reload may fire from a process that is going away
    // (ADR 0018). Dropping the handles stops watchers and reload tasks.
    state.projects.octane_watchers.write().await.clear();

    // Stop P2P sync first. Take it out under the write lock, then release the
    // lock before `stop().await` so the guard is never held across the await.
    let sync = state.sync.write().await.take();
    if let Some(sync) = sync
        && let Err(e) = sync.stop().await
    {
        log::warn!("[App] Sync shutdown error: {}", e);
    }

    tokio::join!(
        php::stop_all_fpm_internal(state.php.running_fpm.clone()),
        state.projects.native_octane.stop_all(),
        caddy::stop_caddy_internal(state.caddy.running.clone()),
        stop_service(state.mailpit.running.clone(), mailpit::SERVICE),
        stop_service(state.reverb.running.clone(), reverb::SERVICE),
        stop_service(state.garage.running.clone(), garage::SERVICE),
        stop_service(state.typesense.running.clone(), typesense::SERVICE),
        datastore::stop_all_services(state.datastore.running_services.clone()),
        cloudflared::stop_all_tunnels_internal(state.tunnels.clone()),
    );
}

#[cfg(windows)]
fn suppress_error_dialogs() {
    use windows_sys::Win32::System::Diagnostics::Debug::{
        SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX, SetErrorMode,
    };
    // SAFETY: SetErrorMode is a Windows API that configures error dialog behavior.
    // Using SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX suppresses error dialogs
    // during shutdown when spawned processes fail. No memory safety concerns.
    unsafe {
        SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX);
    }
}

pub fn shutdown_processes(app_handle: &tauri::AppHandle) {
    #[cfg(windows)]
    if is_windows_session_ending() {
        log::info!("[App] Windows session ending, skipping process cleanup");
        suppress_error_dialogs();
        return;
    }
    tauri::async_runtime::block_on(shutdown_processes_async(app_handle));
}

pub fn initiate_quit(app: &tauri::AppHandle) {
    if SHUTTING_DOWN.swap(true, Ordering::SeqCst) {
        return;
    }

    if let Some(window) = app.get_webview_window("main") {
        let _ = window.destroy();
    }
    #[cfg(target_os = "macos")]
    let _ = app.set_dock_visibility(false);

    let app_handle = app.clone();
    tauri::async_runtime::spawn(async move {
        shutdown_processes_async(&app_handle).await;
        app_handle.exit(0);
    });
}

#[cfg(windows)]
pub fn is_windows_session_ending() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SHUTTINGDOWN};
    // SAFETY: GetSystemMetrics is a read-only Windows API call. SM_SHUTTINGDOWN
    // returns a boolean metric with no memory safety implications.
    unsafe { GetSystemMetrics(SM_SHUTTINGDOWN) != 0 }
}

pub fn setup_ctrlc_handler(handle: &tauri::AppHandle) {
    let app_handle = handle.clone();
    if let Err(e) = ctrlc::set_handler(move || {
        if SHUTTING_DOWN.swap(true, Ordering::SeqCst) {
            std::process::exit(0);
        }
        log::info!("[App] Received Ctrl+C, shutting down...");
        shutdown_processes(&app_handle);
        std::process::exit(0);
    }) {
        log::warn!("[App] Failed to set Ctrl+C handler: {}", e);
    }
}
