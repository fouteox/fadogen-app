mod release;

use super::super::error::Result;
use crate::infra::{
    DOWNLOAD_TIMEOUT,
    download::{download_verified, spawn_extract_cleanup},
    error::InfraError,
    extract_archive, fetch_json, paths,
};
use std::env::{self, consts::EXE_SUFFIX};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

const RELEASES: &str = "https://go.dev/dl/?mode=json";

fn executable() -> String {
    format!("go{EXE_SUFFIX}")
}

/// The shell launcher is only installed for an SDK managed by Fadogen.
/// Skip that launcher when looking for an independent Go installation.
pub(super) fn system_go(path: &OsStr, shims: &Path) -> Option<PathBuf> {
    let dirs = env::split_paths(path).filter(|p| p.is_absolute() && p != shims);
    let search = env::join_paths(dirs).ok()?;
    // An empty search path makes which look in the working directory, here the shims.
    if search.is_empty() {
        return None;
    }
    which::which_in("go", Some(search), shims).ok()
}

async fn install(storage: &Path) -> Result<()> {
    let releases: Vec<release::Release> = fetch_json(RELEASES, DOWNLOAD_TIMEOUT).await?;
    let os = match env::consts::OS {
        "macos" => "darwin",
        other => other,
    };
    let arch = match env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        other => other,
    };
    let archive = release::archive(&releases, os, arch)
        .ok_or_else(|| InfraError::Download(format!("No stable Go archive for {os}/{arch}")))?;
    let temp = tempfile::tempdir_in(storage)?;
    let path = temp.path().join(if cfg!(windows) {
        "sdk.zip"
    } else {
        "sdk.tar.gz"
    });
    let url = format!("https://go.dev/dl/{}", archive.filename);
    download_verified(&url, &path, &archive.sha256).await?;
    let destination = storage.join("go");
    spawn_extract_cleanup(
        &path,
        || {},
        move |archive| {
            let sdk = extract_archive(archive, temp.path(), "sdk", true)?;
            if !sdk.join("bin").join(executable()).is_file() {
                return Err(InfraError::Download("Missing Go executable".into()));
            }
            std::fs::rename(sdk, destination)?;
            Ok(())
        },
    )
    .await?;
    Ok(())
}

pub(super) fn managed_go(storage: &Path) -> PathBuf {
    storage.join("go").join("bin").join(executable())
}

async fn resolve(storage: &Path, shims: &Path, path: &OsStr) -> Result<PathBuf> {
    if let Some(binary) = system_go(path, shims) {
        return Ok(binary);
    }
    static INSTALL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _guard = INSTALL.lock().await;
    let binary = managed_go(storage);
    if !binary.is_file() {
        tokio::fs::create_dir_all(storage).await?;
        install(storage).await?;
    }
    Ok(binary)
}

pub async fn prepare() -> Result<PathBuf> {
    let storage = paths::bin_dir()?;
    let shims = paths::shims_dir()?;
    let binary = resolve(&storage, &shims, &env::var_os("PATH").unwrap_or_default()).await?;
    if binary.starts_with(storage.join("go")) {
        crate::domain::shell::install_all_shims(&storage, &shims)
            .map_err(|error| InfraError::Path(error.to_string()))?;
    }
    Ok(binary)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infra::command::silent_async_cmd;

    #[tokio::test]
    #[ignore = "Downloads the current Go SDK from go.dev on hosted runners"]
    async fn go_sdk_installation_and_reuse() {
        let root = tempfile::tempdir().unwrap();
        let storage = root.path().join("bin");
        let shims = root.path().join("shims");
        let go = resolve(&storage, &shims, OsStr::new("")).await.unwrap();
        let output = silent_async_cmd(&go).arg("version").output().await.unwrap();
        assert!(output.status.success());
        assert!(output.stdout.starts_with(b"go version go"));
        let external = root.path().join("other");
        assert_eq!(
            resolve(&external, &shims, go.parent().unwrap().as_os_str())
                .await
                .unwrap(),
            go
        );
        assert!(!external.exists());
    }
}
