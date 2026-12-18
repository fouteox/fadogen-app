use std::time::Duration;

use gtk::gdk::{Display, Rectangle, WindowState};
use gtk::{glib, prelude::*};
use tauri::Manager;

pub(in crate::app) fn watch_monitor_removal(app: &tauri::AppHandle) {
    // Wayland compositors own window placement.
    let Some(display) = Display::default().filter(|d| d.backend().is_x11()) else {
        return;
    };
    let app = app.clone();
    display.connect_monitor_removed(move |_, removed| {
        let old_area = removed.geometry();
        let app = app.clone();
        // Let the window manager handle the new layout first. A tray action
        // may have recreated the main window since startup.
        glib::timeout_add_local_once(Duration::from_millis(250), move || {
            let Some(window) = app
                .get_webview_window("main")
                .and_then(|w| w.gtk_window().ok())
            else {
                return;
            };
            let Some(native) = window.window() else {
                return;
            };
            let display = native.display();
            let Some(target) = display.monitor_at_window(&native) else {
                return;
            };
            let screens =
                (0..display.n_monitors()).filter_map(|i| display.monitor(i).map(|m| m.geometry()));
            if let Some((x, y)) = recover(
                native.frame_extents(),
                native.state(),
                old_area,
                screens,
                target.workarea(),
            ) {
                window.move_(x, y);
            }
        });
    });
}

fn recover(
    frame: Rectangle,
    state: WindowState,
    removed: Rectangle,
    mut screens: impl Iterator<Item = Rectangle>,
    work: Rectangle,
) -> Option<(i32, i32)> {
    if state.intersects(
        WindowState::WITHDRAWN
            | WindowState::ICONIFIED
            | WindowState::MAXIMIZED
            | WindowState::FULLSCREEN
            | WindowState::TILED,
    ) || work.width() <= 0
        || work.height() <= 0
        || frame.width() <= 0
        || frame.height() <= 0
    {
        return None;
    }
    // A window can straddle displays. Only recover a lost centre, in GDK
    // logical coordinates including the window manager's decorations.
    let center = Rectangle::new(
        frame.x().saturating_add(frame.width() / 2),
        frame.y().saturating_add(frame.height() / 2),
        1,
        1,
    );
    removed.intersect(&center)?;
    if screens.any(|screen| screen.intersect(&center).is_some()) {
        return None;
    }
    let fit = |pos: i32, size: i32, start: i32, span: i32| {
        pos.clamp(start, start.saturating_add((span - size).max(0)))
    };
    Some((
        fit(frame.x(), frame.width(), work.x(), work.width()),
        fit(frame.y(), frame.height(), work.y(), work.height()),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use Rectangle as R;

    fn recover_right(x: i32, state: WindowState) -> Option<(i32, i32)> {
        let primary = R::new(0, 0, 1440, 900);
        recover(
            R::new(x, 175, 952, 675),
            state,
            R::new(1440, 120, 1280, 800),
            [primary].into_iter(),
            primary,
        )
    }

    #[test]
    fn openbox_leaves_only_a_sliver_visible() {
        assert_eq!(recover_right(1345, WindowState::empty()), Some((488, 175)));
        assert_eq!(recover_right(488, WindowState::empty()), None);
    }

    #[test]
    fn leave_special_window_states_to_the_manager() {
        for state in [
            WindowState::WITHDRAWN,
            WindowState::ICONIFIED,
            WindowState::MAXIMIZED,
            WindowState::FULLSCREEN,
            WindowState::TILED,
        ] {
            assert_eq!(recover_right(1345, state), None);
        }
    }

    #[test]
    fn respect_adjacent_screens_and_unrelated_placements() {
        let left = R::new(-1440, 0, 1440, 900);
        let right = R::new(0, 0, 1280, 800);
        let removed = R::new(0, 0, 1920, 1080);
        for x in [-400, -2400] {
            assert_eq!(
                recover(
                    R::new(x, 100, 952, 675),
                    WindowState::empty(),
                    removed,
                    [left, right].into_iter(),
                    left
                ),
                None
            );
        }
    }

    #[test]
    fn use_work_area_and_keep_oversized_windows_at_the_top() {
        let left = R::new(-1440, -900, 1440, 900);
        let removed = R::new(0, -900, 1440, 900);
        let frame = R::new(10, -800, 952, 1000);
        let work = R::new(-1440, -860, 1410, 860);
        assert_eq!(
            recover(
                frame,
                WindowState::empty(),
                removed,
                [left].into_iter(),
                work
            ),
            Some((-982, -860))
        );
    }
}
