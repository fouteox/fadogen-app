use super::{lifecycle::initiate_quit, window::show_main_window};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

pub fn build_tray_icon(
    app: &mut tauri::App,
) -> std::result::Result<(), Box<dyn std::error::Error>> {
    TrayIconBuilder::with_id("main")
        .icon_templated(
            app.default_window_icon()
                .expect("Default window icon must be set in tauri.conf.json")
                .clone(),
        )
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "show" => show_main_window(app),
            "quit" => initiate_quit(app),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main_window(tray.app_handle());
            }
        })
        .build(app)?;
    if let Some(tray) = app.tray_by_id("main") {
        tray.set_visible(false)?;
    }
    Ok(())
}
