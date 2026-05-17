//! Mailpit domain models.

use crate::domain::services::core::process::ManagedProcess;
use serde::{Deserialize, Serialize};
use std::process::Child;

/// Mailpit SMTP port (for sending emails).
pub const MAILPIT_SMTP_PORT: u16 = 1025;

/// Mailpit UI port (web interface).
pub const MAILPIT_UI_PORT: u16 = 8025;

/// Mailpit process status.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum MailpitStatus {
    Stopped,
    Running,
}

/// Response from get_mailpit_status command.
/// Includes the status and any startup error that occurred.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct MailpitStatusResponse {
    pub status: MailpitStatus,
    // See `CaddyStatusResponse::startup_error` for the rationale.
    #[specta(type = Option<crate::error::AppError>)]
    pub startup_error: Option<serde_json::Value>,
    pub smtp_port: u16,
    pub ui_port: u16,
}

/// Tracks the running Mailpit process.
pub struct RunningMailpit {
    pub child: Child,
    pub pid: u32,
}

impl ManagedProcess for RunningMailpit {
    fn child_mut(&mut self) -> &mut Child {
        &mut self.child
    }
    fn pid(&self) -> u32 {
        self.pid
    }
}
