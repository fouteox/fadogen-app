//! A regular Dock app can open its status menu on the desktop behind a full-screen
//! Space. Keep the status item in an accessory process so the main window never
//! has to move, lose focus or change its Dock policy to display a menu.

use super::{initiate_quit, macos_tray_icon, show_main_window};
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
use std::io::{self, BufRead};
use std::process::Stdio;
use std::sync::Arc;
use tauri::{Listener, Manager};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::watch;
use tray_icon::{
    Icon, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem},
};

pub(crate) const ARG: &str = "--fadogen-menu-bar";

#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
struct Labels {
    show: String,
    quit: String,
}

// A reload can send the same labels again. Only replace the helper when the
// language really changes, so an open menu survives a redundant update.
fn update_labels(tx: &watch::Sender<Option<Labels>>, payload: &str) {
    let Ok(labels) = serde_json::from_str::<Labels>(payload) else {
        return;
    };
    tx.send_if_modified(|current| {
        if current.as_ref() == Some(&labels) {
            return false;
        }
        *current = Some(labels);
        true
    });
}

pub fn build_tray_icon(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let binary = tauri::process::current_binary(&app.env())?;
    let (tx, mut rx) = watch::channel(None);
    app.listen("tray-labels", move |event| {
        update_labels(&tx, event.payload())
    });
    let handle = app.handle().clone();
    tauri::async_runtime::spawn(async move {
        if rx.changed().await.is_err() {
            return;
        }
        while rx.has_changed().is_ok() {
            let Some(labels) = rx.borrow_and_update().clone() else {
                break;
            };
            if let Err(error) = serve(&handle, &binary, labels, &mut rx).await {
                log::warn!("Menu bar helper stopped: {error}");
                tokio::time::sleep(std::time::Duration::from_secs(3)).await;
            }
        }
    });
    Ok(())
}

async fn serve(
    app: &tauri::AppHandle,
    binary: &std::path::Path,
    labels: Labels,
    rx: &mut watch::Receiver<Option<Labels>>,
) -> io::Result<()> {
    let mut child = Command::new(binary)
        .args([ARG, &labels.show, &labels.quit])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let mut actions = BufReader::new(child.stdout.take().expect("piped stdout")).lines();
    loop {
        tokio::select! {
            _ = rx.changed() => {
                // Closing stdin stops the old item before its replacement appears.
                drop(child.stdin.take());
                child.wait().await?;
                return Ok(());
            }
            line = actions.next_line() => match line?.as_deref() {
                Some("show") => show_main_window(app),
                Some("quit") => initiate_quit(app),
                Some(_) => {},
                None => return Err(io::Error::other(child.wait().await?.to_string())),
            },
        }
    }
}

pub(crate) fn run(show: String, quit: String) -> Result<(), Box<dyn std::error::Error>> {
    let mtm = MainThreadMarker::new().expect("Menu bar must run on the main thread");
    let app = NSApplication::sharedApplication(mtm);
    if !app.setActivationPolicy(NSApplicationActivationPolicy::Accessory) {
        return Err("Cannot start the menu bar in accessory mode".into());
    }

    // The parent owns the only writer. EOF also removes the icon on a crash.
    std::thread::spawn(|| {
        let _ = io::stdin().lock().fill_buf();
        std::process::exit(0);
    });

    let menu = Menu::new();
    menu.append(&MenuItem::with_id("show", show, true, None))?;
    menu.append(&MenuItem::with_id("quit", quit, true, None))?;
    MenuEvent::set_event_handler(Some(Arc::new(|event| println!("{}", event.id().as_ref()))));
    TrayIconEvent::set_event_handler(Some(|event| {
        if matches!(
            event,
            TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            }
        ) {
            println!("show");
        }
    }));
    let image = macos_tray_icon()?;
    let icon = Icon::from_rgba(image.rgba().to_vec(), image.width(), image.height())?;
    let _tray = TrayIconBuilder::new()
        .with_icon_templated(icon)
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .build()?;
    app.run();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_new_translation_replaces_the_menu() {
        let (tx, mut rx) = watch::channel(None);
        let english = r#"{"show":"Show","quit":"Quit"}"#;
        update_labels(&tx, english);
        assert!(rx.has_changed().unwrap());
        assert_eq!(rx.borrow_and_update().as_ref().unwrap().show, "Show");

        update_labels(&tx, english);
        update_labels(&tx, r#"{"show":"Afficher"}"#);
        assert!(!rx.has_changed().unwrap());

        update_labels(&tx, r#"{"show":"Afficher","quit":"Quitter"}"#);
        assert!(rx.has_changed().unwrap());
        assert_eq!(rx.borrow().as_ref().unwrap().quit, "Quitter");
    }
}
