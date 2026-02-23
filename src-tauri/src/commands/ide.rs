//! IDE Tauri commands.

use crate::domain::ide::model::{Ide, IdeInfo};
use crate::error::Result;

#[tauri::command]
pub fn detect_installed_ides() -> Vec<IdeInfo> {
    Ide::ALL
        .iter()
        .filter(|ide| ide.is_installed())
        .map(|ide| IdeInfo {
            id: *ide,
            display_name: ide.display_name().to_string(),
        })
        .collect()
}

#[tauri::command]
pub fn open_in_ide(ide: Ide, path: String) -> Result<()> {
    ide.open(&path)
}
