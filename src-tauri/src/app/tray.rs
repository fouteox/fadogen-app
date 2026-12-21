use super::{lifecycle::initiate_quit, window::show_main_window};

#[cfg(target_os = "macos")]
pub(crate) mod macos;
#[cfg(target_os = "macos")]
pub use macos::build_tray_icon;
#[cfg(not(target_os = "macos"))]
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

#[cfg(target_os = "macos")]
fn macos_tray_icon() -> tauri::Result<tauri::image::Image<'static>> {
    // include_image! can race when the library and its tests share OUT_DIR.
    tauri::image::Image::from_bytes(include_bytes!("../../icons/tray-icon.png"))
}

#[cfg(not(target_os = "macos"))]
pub fn build_tray_icon(
    app: &mut tauri::App,
) -> std::result::Result<(), Box<dyn std::error::Error>> {
    let icon = app
        .default_window_icon()
        .ok_or("Default window icon must be set in tauri.conf.json")?
        .clone();

    TrayIconBuilder::with_id("main")
        .icon_templated(icon)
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

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::macos_tray_icon;

    #[test]
    fn macos_tray_has_retina_resolution_and_template_pixels() {
        let icon = macos_tray_icon().expect("Valid tray icon PNG");
        assert_eq!((icon.width(), icon.height()), (36, 36));
        assert_eq!(icon.rgba().len(), 36 * 36 * 4);
        let pixels = icon.rgba().as_chunks::<4>().0;
        assert!(pixels.iter().any(|pixel| pixel[3] == 0));
        assert!(pixels.iter().any(|pixel| pixel[3] == 255));
        assert!(
            pixels
                .iter()
                .all(|pixel| pixel[3] == 0 || pixel[..3] == [0, 0, 0])
        );
    }

    #[test]
    fn macos_tray_circle_preserves_edge_coverage() {
        let icon = macos_tray_icon().expect("Valid tray icon PNG");
        // Sample the unobstructed edge of the 14-point wheel at Retina scale.
        // Low-resolution masking must not erode the antialiased circle boundary.
        for (x, y) in [
            (3, 13),
            (4, 11),
            (6, 9),
            (8, 8),
            (2, 18),
            (3, 26),
            (4, 28),
            (8, 31),
        ] {
            let mut covered = 0;
            for sx in 0..32 {
                for sy in 0..32 {
                    let dx = f64::from(x) + (f64::from(sx) + 0.5) / 32.0 - 16.0;
                    let dy = f64::from(y) + (f64::from(sy) + 0.5) / 32.0 - 20.0;
                    if dx * dx + dy * dy <= 14.0 * 14.0 {
                        covered += 1;
                    }
                }
            }
            let expected = f64::from(covered) / 1024.0;
            let index = ((y * icon.width() + x) * 4 + 3) as usize;
            let actual = f64::from(icon.rgba()[index]) / 255.0;
            assert!(
                (actual - expected).abs() < 0.08,
                "Incorrect circle coverage at ({x}, {y}): {actual}, expected {expected}",
            );
        }
    }
}
