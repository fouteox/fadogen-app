//! Tauri commands for Mailpit management.
//!
//! Mailpit is a mandatory service that starts automatically with the app.
//! Users cannot start/stop it manually, only view its status and logs.

use crate::AppState;
use crate::domain::services::mailpit::model::{
    MAILPIT_SMTP_PORT, MAILPIT_UI_PORT, MailpitStatus, MailpitStatusResponse,
};
use crate::error::Result;
use tauri::State;

/// Gets the current Mailpit status including any startup error.
#[tauri::command]
#[specta::specta]
pub async fn get_mailpit_status(state: State<'_, AppState>) -> Result<MailpitStatusResponse> {
    let mailpit = state.mailpit.running.read().await;
    let startup_error = state.mailpit.startup_error.read().await;

    let status = if mailpit.is_some() {
        MailpitStatus::Running
    } else {
        MailpitStatus::Stopped
    };

    Ok(MailpitStatusResponse {
        status,
        startup_error: startup_error.clone(),
        smtp_port: MAILPIT_SMTP_PORT,
        ui_port: MAILPIT_UI_PORT,
    })
}

/// Gets the buffered Mailpit logs.
#[tauri::command]
#[specta::specta]
pub fn get_mailpit_logs(state: State<'_, AppState>) -> Vec<String> {
    crate::domain::services::singleton::get_logs(&state.mailpit.logs)
}

/// Clears the buffered Mailpit logs.
#[tauri::command]
#[specta::specta]
pub fn clear_mailpit_logs(state: State<'_, AppState>) {
    crate::domain::services::singleton::clear_logs(&state.mailpit.logs);
}
