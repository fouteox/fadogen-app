//! IDE Tauri commands.

use crate::domain::ide::model::{Ide, IdeInfo};
use crate::error::Result;

#[tauri::command]
pub async fn detect_installed_ides() -> Vec<IdeInfo> {
    // `is_installed` stats well-known install paths, so run the probe off the
    // async runtime's worker threads.
    tokio::task::spawn_blocking(|| {
        Ide::ALL
            .iter()
            .filter(|ide| ide.is_installed())
            .map(|ide| IdeInfo {
                id: *ide,
                display_name: ide.display_name().to_string(),
            })
            .collect()
    })
    .await
    .unwrap_or_default()
}

#[tauri::command]
pub async fn open_in_ide(ide: Ide, path: String) -> Result<()> {
    tokio::task::spawn_blocking(move || ide.open(&path))
        .await
        .map_err(std::io::Error::other)?
}
