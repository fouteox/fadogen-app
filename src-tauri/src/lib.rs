mod app;
mod commands;
mod domain;
mod error;
mod infra;
mod shared;
mod state;

pub use infra::paths;
pub use infra::pid;
pub use shared::event_emitter::{EventEmit, EventEmitter};
pub use state::AppState;

/// Creates an `EventEmitter` backed by a Tauri `AppHandle`.
pub(crate) fn tauri_emitter(app: &tauri::AppHandle) -> EventEmitter {
    let app = app.clone();
    std::sync::Arc::new(move |event: &str, payload: serde_json::Value| {
        if let Err(e) = tauri::Emitter::emit(&app, event, payload) {
            log::warn!("Failed to emit event {event}: {e}");
        }
    })
}

pub fn run() {
    app::run();
}
