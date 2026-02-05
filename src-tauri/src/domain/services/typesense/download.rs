//! Typesense download and installation.

use super::model::TypesenseMetadata;
use crate::error::{AppError, Result};
use crate::infrastructure::{
    archive_extension_from_filename, create_download_client, download_with_progress,
    extract_archive, fetch_json, paths, BINARIES_BASE_URL,
};
use log::{debug, info};

fn metadata_url() -> String {
    let platform = paths::platform_name();
    let arch = paths::arch_name();
    format!(
        "{}/metadata-typesense-{}-{}.json",
        BINARIES_BASE_URL, platform, arch
    )
}
const DOWNLOAD_TIMEOUT: u64 = 300; // 5 minutes

/// Fetches Typesense metadata from the server.
pub async fn fetch_metadata() -> Result<TypesenseMetadata> {
    let url = metadata_url();
    debug!("[Typesense] Fetching metadata from {}", url);
    let metadata: TypesenseMetadata = fetch_json(&url, DOWNLOAD_TIMEOUT).await?;
    Ok(metadata)
}

/// Downloads and extracts Typesense to the installation directory.
pub async fn download_and_extract(
    app: &tauri::AppHandle,
    metadata: &TypesenseMetadata,
) -> Result<()> {
    let install_dir = paths::typesense_binary_dir()?;
    let parent_dir = install_dir.parent().unwrap_or(&install_dir);

    info!("[Typesense] Installing to {}", install_dir.display());
    tokio::fs::create_dir_all(parent_dir).await?;

    let download_url = format!("{}/{}", BINARIES_BASE_URL, metadata.filename);
    info!("[Typesense] Downloading from {}", download_url);

    let extension = archive_extension_from_filename(&metadata.filename);
    let temp_archive = parent_dir.join(format!("typesense-downloading.{}", extension));

    let client = create_download_client(DOWNLOAD_TIMEOUT)?;
    download_with_progress(
        app,
        &client,
        &download_url,
        &temp_archive,
        "typesense:download_progress",
        Some(&metadata.latest),
    )
    .await?;

    info!("[Typesense] Download complete, extracting...");

    let archive = temp_archive.clone();
    let dest = parent_dir.to_path_buf();
    tokio::task::spawn_blocking(move || extract_archive(&archive, &dest, "typesense", false))
        .await
        .map_err(|e| AppError::Download(format!("Task join error: {}", e)))??;

    let _ = tokio::fs::remove_file(&temp_archive).await;

    let binary_path = paths::typesense_binary_path()?;
    if !binary_path.exists() {
        return Err(AppError::Download(format!(
            "Extraction failed: typesense-server binary not found at {}",
            binary_path.display()
        )));
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&binary_path, std::fs::Permissions::from_mode(0o755))?;
    }

    info!("[Typesense] Installation complete");
    Ok(())
}

/// Removes the Typesense installation.
pub async fn remove_installation() -> Result<()> {
    let install_dir = paths::typesense_binary_dir()?;
    if tokio::fs::try_exists(&install_dir).await.unwrap_or(false) {
        tokio::fs::remove_dir_all(&install_dir).await?;
    }

    let data_dir = paths::typesense_data_dir()?;
    if tokio::fs::try_exists(&data_dir).await.unwrap_or(false) {
        tokio::fs::remove_dir_all(&data_dir).await?;
    }

    Ok(())
}
