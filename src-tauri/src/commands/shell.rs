//! Tauri commands for the shell integration.

use tauri::State;

use crate::AppState;
use crate::domain::settings::repository;
use crate::domain::shell::{self, ShellWarning};
use crate::error::Result;

/// The startup files the user still has to complete by hand, once the
/// startup setup has run: a file that now holds its line, and the uncovered
/// shell the user said was done, are left out.
#[tauri::command]
#[specta::specta]
pub async fn get_shell_warnings(state: State<'_, AppState>) -> Result<Vec<ShellWarning>> {
    let warnings = startup_warnings(&state).await;
    let dismissed = repository::get_dismissed_uncovered_shell(&state.db).await?;
    Ok(shell::outstanding(&warnings, dismissed.as_deref()))
}

/// Records that the user added the line for their uncovered login shell,
/// which hides its warning until the login shell changes.
#[tauri::command]
#[specta::specta]
pub async fn dismiss_uncovered_shell(state: State<'_, AppState>) -> Result<()> {
    let warnings = startup_warnings(&state).await;
    let uncovered = warnings
        .iter()
        .find_map(|warning| warning.reason.uncovered_shell());
    if let Some(shell) = uncovered {
        repository::set_dismissed_uncovered_shell(&state.db, shell).await?;
    }
    Ok(())
}

/// What the startup setup left to the user, waiting for it to run.
async fn startup_warnings(state: &AppState) -> Vec<ShellWarning> {
    state
        .shell_warnings
        .subscribe()
        .wait_for(Option::is_some)
        .await
        .map(|warnings| warnings.clone().unwrap_or_default())
        .unwrap_or_default()
}
