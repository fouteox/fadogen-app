use crate::domain::services::core::process::stop_service;
use crate::domain::services::{
    caddy, cloudflared, datastore, garage, mailpit, php, reverb, typesense,
};
use crate::state::AppState;
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::Manager;

pub(crate) static SHUTTING_DOWN: AtomicBool = AtomicBool::new(false);

/// Whether the user opened the app again while it was stopping its services.
static LAUNCHED_WHILE_QUITTING: AtomicBool = AtomicBool::new(false);

/// Answers a launch that found this instance running: its window comes back,
/// or the app starts again once it has quit.
pub fn launched_again(app: &tauri::AppHandle) {
    if SHUTTING_DOWN.load(Ordering::SeqCst) {
        LAUNCHED_WHILE_QUITTING.store(true, Ordering::SeqCst);
        return;
    }
    // Asked from another thread, the main one takes it in its event loop, so
    // after a setup that is still running.
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let handle = app.clone();
        if let Err(e) = app.run_on_main_thread(move || super::window::show_main_window(&handle)) {
            log::warn!("[App] Window not shown to a second launch: {e}");
        }
    });
}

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
        state.projects.processes.stop_all(),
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
        SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX,
    };
    use winwrap::raw::um::errhandlingapi::SetErrorMode;

    SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX);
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
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};

    static QUIT_PENDING: AtomicBool = AtomicBool::new(false);
    if SHUTTING_DOWN.load(Ordering::SeqCst) || QUIT_PENDING.swap(true, Ordering::SeqCst) {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if app.state::<AppState>().tunnels.read().await.is_empty() {
            quit_confirmed(&app);
            return;
        }
        let (message, confirm, cancel) = if super::project_feedback::french(&app).await {
            (
                "Quitter Fadogen arrêtera les partages en cours. Les liens publics ne fonctionneront plus.",
                "Quitter et arrêter le partage",
                "Annuler",
            )
        } else {
            (
                "Quitting Fadogen will stop sharing. Public links will no longer work.",
                "Quit and stop sharing",
                "Cancel",
            )
        };
        app.dialog()
            .message(message)
            .title("Fadogen")
            .buttons(MessageDialogButtons::OkCancelCustom(
                confirm.into(),
                cancel.into(),
            ))
            .show(move |confirmed| {
                if confirmed {
                    quit_confirmed(&app);
                } else {
                    QUIT_PENDING.store(false, Ordering::SeqCst);
                }
            });
    });
}

fn quit_confirmed(app: &tauri::AppHandle) {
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
        if LAUNCHED_WHILE_QUITTING.load(Ordering::SeqCst) {
            app_handle.request_restart();
        } else {
            app_handle.exit(0);
        }
    });
}

#[cfg(windows)]
pub fn is_windows_session_ending() -> bool {
    winsafe::GetSystemMetrics(winsafe::co::SM::SHUTTINGDOWN) != 0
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
