use tauri::Manager;

use crate::AppState;

#[cfg(target_os = "linux")]
pub(super) mod placement;

pub fn show_main_window(app: &tauri::AppHandle) {
    app.state::<AppState>()
        .initial_minimize_pending
        .store(false, std::sync::atomic::Ordering::Relaxed);

    #[cfg(target_os = "macos")]
    let _ = app.set_dock_visibility(true);

    if let Some(window) = app.get_webview_window("main") {
        #[cfg(not(target_os = "macos"))]
        let _ = window.set_skip_taskbar(false);
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    } else {
        #[cfg(target_os = "linux")]
        if let Some(conf) = app.config().app.windows.first().cloned() {
            match tauri::WebviewWindowBuilder::from_config(app, &conf).and_then(|b| b.build()) {
                Ok(window) => {
                    let _ = window.show();
                    let _ = window.set_focus();
                }
                Err(e) => log::error!("[App] Failed to recreate window: {e}"),
            }
        }
    }
}

#[cfg(not(target_os = "linux"))]
pub fn hide_main_window(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.hide();
        #[cfg(windows)]
        let _ = window.set_skip_taskbar(true);
    }
    #[cfg(target_os = "macos")]
    let _ = app.set_dock_visibility(false);
}

// Orca can skip an updated description when focus stays on the edited port.
// Use the window's ATK object without replacing the input or its undo history.
#[cfg(target_os = "linux")]
pub(super) fn listen_for_port_errors(app: &tauri::AppHandle) {
    use gtk::glib::prelude::ObjectExt;
    use gtk::glib::subclass::SignalId;
    use gtk::prelude::WidgetExt;
    use tauri::Listener;

    let handle = app.clone();
    app.listen("process:invalid-port", move |event| {
        let Ok(message) = serde_json::from_str::<String>(event.payload()) else {
            return;
        };
        let app = handle.clone();
        let _ = handle.run_on_main_thread(move || {
            let Some(accessible) = app
                .get_webview_window("main")
                .and_then(|window| window.gtk_window().ok())
                .and_then(|window| window.accessible())
            else {
                return;
            };
            // The notification signal was introduced in ATK 2.50.
            if let Some(signal) = SignalId::lookup("notification", accessible.type_()) {
                accessible.emit::<()>(signal, &[&message, &gtk::atk::ffi::ATK_LIVE_ASSERTIVE]);
            }
        });
    });
}
