use tauri::Manager;

use crate::AppState;

pub fn show_main_window(app: &tauri::AppHandle) {
    app.state::<AppState>()
        .initial_minimize_pending
        .store(false, std::sync::atomic::Ordering::Relaxed);

    #[cfg(target_os = "macos")]
    let _ = app.set_dock_visibility(true);

    match app.get_webview_window("main") {
        Some(window) => {
            #[cfg(not(target_os = "macos"))]
            let _ = window.set_skip_taskbar(false);
            let _ = window.unminimize();
            let _ = window.show();
            let _ = window.set_focus();
        }
        None =>
        {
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
