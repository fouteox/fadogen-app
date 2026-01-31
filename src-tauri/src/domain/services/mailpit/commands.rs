//! Tauri commands for Mailpit management.
//!
//! Mailpit is a mandatory service that starts automatically with the app.
//! Users cannot start/stop it manually, only view its status and logs.

use super::model::{MailpitStatus, MailpitStatusResponse, MAILPIT_SMTP_PORT, MAILPIT_UI_PORT};
use crate::error::Result;
use crate::AppState;
use tauri::State;

/// Gets the current Mailpit status including any startup error.
#[tauri::command]
pub async fn get_mailpit_status(state: State<'_, AppState>) -> Result<MailpitStatusResponse> {
    let mailpit = state.running_mailpit.read().await;
    let startup_error = state.mailpit_startup_error.read().await;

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
pub fn get_mailpit_logs(state: State<'_, AppState>) -> Vec<String> {
    state
        .mailpit_logs
        .read()
        .map(|logs| logs.iter().cloned().collect())
        .unwrap_or_default()
}

/// Clears the buffered Mailpit logs.
#[tauri::command]
pub fn clear_mailpit_logs(state: State<'_, AppState>) {
    if let Ok(mut logs) = state.mailpit_logs.write() {
        logs.clear();
    }
}
