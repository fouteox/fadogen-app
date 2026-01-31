//! Tauri commands for shell integration.

use crate::error::Result;

use super::integration;
use super::model::ShellIntegrationStatus;

/// Gets the current shell integration status.
#[tauri::command]
pub fn get_shell_integration_status() -> Result<ShellIntegrationStatus> {
    integration::get_shell_integration_status()
}

/// Enables shell integration (modifies shell config or registry).
#[tauri::command]
pub fn enable_shell_integration() -> Result<()> {
    integration::enable_shell_integration()
}

/// Disables shell integration.
#[tauri::command]
pub fn disable_shell_integration() -> Result<()> {
    integration::disable_shell_integration()
}
