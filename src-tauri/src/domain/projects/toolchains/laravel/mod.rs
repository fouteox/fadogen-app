mod version;

use super::super::error::{ProjectError, Result};
use super::download_with_checksum;
use crate::infra::{
    command::silent_cmd,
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
fn probe(binary: &Path) -> std::process::Command {
    let mut cmd = silent_cmd(binary);
    cmd.env("LARAVEL_CLI_UPDATE_ATTEMPTED", "1")
        .arg("--version");
    cmd
}

fn reported_version(output: &std::process::Output) -> Option<&str> {
    if !output.status.success() {
        return None;
    }
    cli_version(std::str::from_utf8(&output.stdout).ok()?)
}

async fn installed_version(binary: &Path) -> Option<String> {
    let output = tokio::process::Command::from(probe(binary))
        .output()
        .await
        .ok()?;
    reported_version(&output).map(str::to_owned)
}

fn publish(candidate: &Path, target: &Path, expected: &str) -> crate::infra::error::Result<()> {
    if reported_version(&probe(candidate).output()?) != Some(expected) {
        return Err(InfraError::Download(
            "Unexpected Laravel CLI version".into(),
        ));
    }
    install_copy(candidate, target, Mode::Executable)?;
    Ok(())
}

async fn install(storage: &Path, version: &str) -> Result<()> {
    let extension = if cfg!(windows) { "zip" } else { "tar.xz" };
    let asset = format!("laravel-cli-{}.{extension}", env!("FADOGEN_TARGET"));
    let url =
        format!("https://github.com/laravel/cli-releases/releases/download/v{version}/{asset}");
    tokio::fs::create_dir_all(storage).await?;
    let temp = tempfile::tempdir_in(storage)?;
    let archive = temp.path().join(asset);
    download_with_checksum(&url, &archive).await?;
    let target = storage.join(executable());
    let expected = version.to_owned();
    spawn_extract_cleanup(
        &archive,
        || {},
        move |archive| {
            let dir = extract_archive(archive, temp.path(), "cli", !cfg!(windows))?;
            publish(&dir.join(executable()), &target, &expected)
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
        install(&storage, latest).await?;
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

    #[cfg(unix)]
    #[test]
    fn rejects_a_mismatched_download_before_replacing_the_installed_cli() {
        use crate::shared::test_exec::write_executable;
        let dir = tempfile::tempdir().unwrap();
        let current = dir.path().join("laravel");
        std::fs::write(&current, b"previous").unwrap();
        let candidate = dir.path().join("candidate");
        write_executable(&candidate, "#!/bin/sh\necho 'Laravel CLI 0.5.4'", 0o755);
        assert!(publish(&candidate, &current, "0.5.5").is_err());
        assert_eq!(std::fs::read(&current).unwrap(), b"previous");
    }

    #[tokio::test]
    #[ignore = "Downloads a real Laravel CLI release from GitHub on hosted runners"]
    async fn laravel_cli_host_archive() {
        let dir = tempfile::tempdir().unwrap();
        install(dir.path(), "0.5.5").await.unwrap();
        assert_eq!(
            installed_version(&dir.path().join(executable()))
                .await
                .as_deref(),
            Some("0.5.5")
        );
    }
}
