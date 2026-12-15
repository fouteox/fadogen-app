mod version;

use super::super::error::{ProjectError, Result};
use super::download_with_checksum;
use crate::infra::{
    command::silent_async_cmd,
    download::spawn_extract_cleanup,
    error::InfraError,
    extract_archive, fetch_json,
    files::{Mode, install_copy},
    paths,
};
use std::env::consts::EXE_SUFFIX;
use std::path::{Path, PathBuf};
use version::cli_version;

#[derive(serde::Deserialize)]
struct Release {
    tag_name: String,
}

fn executable() -> String {
    format!("laravel{EXE_SUFFIX}")
}

/// Do not search PATH: Herd and the PHP installer expose the same command.
async fn installed_version(binary: &Path) -> Option<String> {
    let output = silent_async_cmd(binary)
        .env("LARAVEL_CLI_UPDATE_ATTEMPTED", "1")
        .arg("--version")
        .output()
        .await
        .ok()?;
    if !output.status.success() {
        return None;
    }
    cli_version(std::str::from_utf8(&output.stdout).ok()?).map(str::to_owned)
}

async fn install(storage: &Path, tag: &str) -> Result<()> {
    let extension = if cfg!(windows) { "zip" } else { "tar.xz" };
    let asset = format!("laravel-cli-{}.{extension}", env!("FADOGEN_TARGET"));
    let url = format!("https://github.com/laravel/cli-releases/releases/download/{tag}/{asset}");
    tokio::fs::create_dir_all(storage).await?;
    let temp = tempfile::tempdir_in(storage)?;
    let archive = temp.path().join(asset);
    download_with_checksum(&url, &archive).await?;
    let target = storage.join(executable());
    spawn_extract_cleanup(
        &archive,
        || {},
        move |archive| {
            let dir = extract_archive(archive, temp.path(), "cli", !cfg!(windows))?;
            install_copy(&dir.join(executable()), &target, Mode::Executable)?;
            Ok(())
        },
    )
    .await?;
    Ok(())
}

pub async fn prepare(update: bool) -> Result<PathBuf> {
    static INSTALL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _guard = INSTALL.lock().await;
    if let Some(home) = dirs::home_dir() {
        let user = home.join(".laravel/bin").join(executable());
        if installed_version(&user).await.is_some() {
            return Ok(user);
        }
    }
    let storage = paths::bin_dir()?;
    let managed = storage.join(executable());
    let current = installed_version(&managed).await;
    if !update && current.is_some() {
        return Ok(managed);
    }
    let release: Release = fetch_json(
        "https://api.github.com/repos/laravel/cli-releases/releases/latest",
        30,
    )
    .await?;
    let latest = release
        .tag_name
        .strip_prefix('v')
        .ok_or_else(|| ProjectError::InvalidInput(release.tag_name.clone()))?;
    let version =
        semver::Version::parse(latest).map_err(|e| InfraError::Download(e.to_string()))?;
    if current
        .as_deref()
        .and_then(|v| semver::Version::parse(v).ok())
        .is_none_or(|v| v < version)
    {
        install(&storage, &release.tag_name).await?;
        if installed_version(&managed).await.as_deref() != Some(latest) {
            return Err(InfraError::Download("Unexpected Laravel CLI version".into()).into());
        }
    }
    Ok(managed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[tokio::test]
    async fn ignores_the_composer_installer_and_disables_cli_self_updates() {
        use crate::shared::test_exec::write_executable;
        let home = tempfile::tempdir().unwrap();
        let binary = home.path().join("laravel");
        write_executable(&binary, "#!/bin/sh\necho 'Laravel Installer 5.26.0'", 0o755);
        assert!(installed_version(&binary).await.is_none());
        write_executable(
            &binary,
            "#!/bin/sh\n[ \"$LARAVEL_CLI_UPDATE_ATTEMPTED\" = 1 ] && [ \"$1\" = --version ] && echo 'Laravel CLI 0.5.5'",
            0o755,
        );
        assert_eq!(installed_version(&binary).await.as_deref(), Some("0.5.5"));
    }

    #[tokio::test]
    #[ignore = "Downloads a real Laravel CLI release from GitHub on hosted runners"]
    async fn laravel_cli_host_archive() {
        let dir = tempfile::tempdir().unwrap();
        install(dir.path(), "v0.5.5").await.unwrap();
        assert_eq!(
            installed_version(&dir.path().join(executable()))
                .await
                .as_deref(),
            Some("0.5.5")
        );
    }
}
