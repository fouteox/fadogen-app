pub mod app;
pub mod blob;
pub mod github;
pub mod ide;
pub mod identity;
pub mod integrations;
pub mod lifecycle;
mod metadata;
pub mod project_processes;
pub mod projects;
pub mod provisioning;
pub mod servers;
pub mod services;
pub mod settings;
pub mod shell;
pub mod teams;

pub use metadata::fetch_all_metadata;

pub mod deployment;

/// Exports text through the desktop save dialog rather than WebView downloads.
pub(crate) async fn save_text_file(
    app: tauri::AppHandle,
    label: &'static str,
    extension: &'static str,
    file_name: &'static str,
    content: String,
) -> crate::error::Result<Option<String>> {
    use crate::infra::error::InfraError;
    use tauri_plugin_dialog::DialogExt;
    let selected = tokio::task::spawn_blocking(move || {
        app.dialog()
            .file()
            .add_filter(label, &[extension])
            .set_file_name(file_name)
            .blocking_save_file()
    })
    .await
    .map_err(|error| InfraError::Path(format!("Save dialog failed: {error}")))?;
    if let Some(path) = selected {
        let destination = path
            .as_path()
            .ok_or_else(|| InfraError::Path("Invalid save path".into()))?;
        let destination = destination.to_owned();
        let saved = tokio::task::spawn_blocking(move || {
            crate::infra::files::save_export(&destination, content.as_bytes())?;
            Ok::<_, std::io::Error>(destination)
        })
        .await
        .map_err(|error| InfraError::Path(format!("Export task failed: {error}")))??;
        return Ok(Some(saved.display().to_string()));
    }
    Ok(None)
}
