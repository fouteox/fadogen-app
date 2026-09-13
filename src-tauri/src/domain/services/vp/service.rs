//! Vite+ service — subprocess wrappers around the `vp` CLI.

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::Command;

use log::{debug, info, warn};

use super::model::{VpListRemoteResponse, VpNodeVersion, VpRemoteVersion, VpStatus, VpUpdate};
use crate::domain::services::error::{Result, ServiceError};
use crate::infra::command::silent_cmd;

/// Locates the `vp` entrypoint through vite-plus's public contract (its bin
/// directory is on the user's `PATH`): this process's `PATH`, imported from the
/// login shell at startup, then the user's current `PATH` when that copy is
/// stale, e.g. right after an install.
pub fn vp_executable() -> Option<PathBuf> {
    super::locate::locate_vp(std::env::var_os("PATH").as_deref(), user_path)
}

/// The `PATH` an interactive login shell configures for the user.
#[cfg(unix)]
fn user_path() -> Option<OsString> {
    let default_shell = if cfg!(target_os = "macos") {
        "/bin/zsh"
    } else {
        "/bin/sh"
    };
    let shell =
        std::env::var_os("SHELL").map_or_else(|| PathBuf::from(default_shell), PathBuf::from);
    super::locate::login_shell_path(&shell, std::time::Duration::from_secs(10))
}

/// The machine then user `Path` values stored in the registry, which the
/// vite-plus installer updates for new processes.
#[cfg(windows)]
fn user_path() -> Option<OsString> {
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ};

    let read = |hive, subkey: &str| -> Option<String> {
        RegKey::predef(hive)
            .open_subkey_with_flags(subkey, KEY_READ)
            .ok()?
            .get_value("Path")
            .ok()
    };
    let entries: Vec<String> = [
        read(
            HKEY_LOCAL_MACHINE,
            r"System\CurrentControlSet\Control\Session Manager\Environment",
        ),
        read(HKEY_CURRENT_USER, "Environment"),
    ]
    .into_iter()
    .flatten()
    .collect();
    (!entries.is_empty()).then(|| OsString::from(entries.join(";")))
}

/// Builds a `vp` command whose `PATH` starts with the directory `vp` was found
/// in, so the shims it manages resolve for its subprocesses.
pub fn vp_cmd() -> Result<Command> {
    let binary = vp_executable()
        .ok_or_else(|| ServiceError::NotInstalled(super::model::DISPLAY_NAME.into()))?;
    let mut cmd = silent_cmd(&binary);

    // Uses the platform path separator (`:` on Unix, `;` on Windows).
    if let (Some(bin_dir), Some(path)) = (binary.parent(), std::env::var_os("PATH")) {
        let mut entries = vec![bin_dir.to_path_buf()];
        entries.extend(std::env::split_paths(&path));
        if let Ok(joined) = std::env::join_paths(entries) {
            cmd.env("PATH", joined);
        }
    }

    Ok(cmd)
}

/// Runs a vp command, returns stdout on success.
fn run_vp(args: &[&str]) -> Result<String> {
    let mut cmd = vp_cmd()?;
    cmd.args(args);

    debug!("[vp] Running: vp {}", args.join(" "));

    let output = cmd
        .output()
        .map_err(|e| ServiceError::Shell(format!("Failed to execute vp: {}", e)))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(ServiceError::Shell(format!(
            "vp {} failed (exit {}): {}",
            args.join(" "),
            output.status.code().unwrap_or(-1),
            stderr.trim()
        )));
    }

    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

/// Gets the vp installation status from local data only (`vp --version`).
///
/// The network-bound update check lives in [`check_update`] so it never blocks
/// the page render.
pub async fn get_status() -> VpStatus {
    match tokio::task::spawn_blocking(|| run_vp(&["--version"])).await {
        Ok(Ok(output)) => {
            let version = output
                .lines()
                .find_map(|line| {
                    line.trim()
                        .strip_prefix("vp v")
                        .or_else(|| line.trim().strip_prefix("vp "))
                })
                .unwrap_or("0.0.0")
                .to_string();
            VpStatus::Ready { version }
        }
        Ok(Err(ServiceError::NotInstalled(_))) => VpStatus::Missing,
        Ok(Err(e)) => {
            warn!("[vp] Failed to get version: {}", e);
            VpStatus::Missing
        }
        Err(e) => {
            warn!("[vp] Task panicked: {}", e);
            VpStatus::Missing
        }
    }
}

/// Checks whether a newer vp release is available via `vp upgrade --check`.
///
/// This hits the network, so it is exposed as its own command consumed by a
/// background query rather than being folded into [`get_status`].
pub async fn check_update() -> VpUpdate {
    let (latest_version, update_available) =
        match tokio::task::spawn_blocking(|| run_vp(&["upgrade", "--check"])).await {
            Ok(Ok(output)) => parse_upgrade_check(&output),
            Ok(Err(ServiceError::NotInstalled(_))) => (None, false),
            Ok(Err(e)) => {
                warn!("[vp] upgrade --check failed: {}", e);
                (None, false)
            }
            Err(e) => {
                warn!("[vp] upgrade --check task panicked: {}", e);
                (None, false)
            }
        };

    VpUpdate {
        latest_version,
        update_available,
    }
}

/// Parses `vp upgrade --check` output for update info.
fn parse_upgrade_check(output: &str) -> (Option<String>, bool) {
    for line in output.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("found vite-plus@")
            && let Some(version) = rest.split_whitespace().next()
        {
            return (Some(version.to_string()), true);
        }
        // "Update available: 0.1.10 → 0.1.11" (unicode or ASCII arrow).
        if trimmed.starts_with("Update available:") {
            for arrow in ["→", "->"] {
                if let Some((_, latest)) = trimmed.rsplit_once(arrow) {
                    return (Some(latest.trim().to_string()), true);
                }
            }
        }
    }
    (None, false)
}

/// Lists locally installed Node.js versions via `vp env list --json`.
/// Returns an empty list when vp is not installed.
pub async fn env_list() -> Result<Vec<VpNodeVersion>> {
    let output = match tokio::task::spawn_blocking(|| run_vp(&["env", "list", "--json"])).await {
        Ok(Ok(out)) => out,
        Ok(Err(ServiceError::NotInstalled(_))) => return Ok(vec![]),
        Ok(Err(e)) => return Err(e),
        Err(e) => return Err(ServiceError::Shell(format!("Task join error: {}", e))),
    };

    let versions: Vec<VpNodeVersion> = serde_json::from_str(&output)
        .map_err(|e| ServiceError::Shell(format!("Failed to parse vp env list output: {}", e)))?;
    Ok(versions)
}

/// Lists remote Node.js versions via `vp env list-remote --json`.
/// Returns an empty list when vp is not installed.
pub async fn env_list_remote() -> Result<Vec<VpRemoteVersion>> {
    let output = match tokio::task::spawn_blocking(|| {
        run_vp(&["env", "list-remote", "--json", "--sort", "desc"])
    })
    .await
    {
        Ok(Ok(out)) => out,
        Ok(Err(ServiceError::NotInstalled(_))) => return Ok(vec![]),
        Ok(Err(e)) => return Err(e),
        Err(e) => return Err(ServiceError::Shell(format!("Task join error: {}", e))),
    };

    let response: VpListRemoteResponse = serde_json::from_str(&output).map_err(|e| {
        ServiceError::Shell(format!("Failed to parse vp env list-remote output: {}", e))
    })?;
    Ok(response.versions)
}

/// Installs a Node.js version via `vp env install <version>`.
pub async fn env_install(version: String) -> Result<()> {
    let v = version.clone();
    tokio::task::spawn_blocking(move || run_vp(&["env", "install", &v]))
        .await
        .map_err(|e| ServiceError::Shell(format!("Task join error: {}", e)))??;
    info!("[vp] Installed Node.js {}", version);
    Ok(())
}

/// Uninstalls a Node.js version via `vp env uninstall <version>`.
pub async fn env_uninstall(version: String) -> Result<()> {
    let v = version.clone();
    tokio::task::spawn_blocking(move || run_vp(&["env", "uninstall", &v]))
        .await
        .map_err(|e| ServiceError::Shell(format!("Task join error: {}", e)))??;
    info!("[vp] Uninstalled Node.js {}", version);
    Ok(())
}

/// Sets the default Node.js version via `vp env default <version>`.
pub async fn env_default(version: String) -> Result<()> {
    let v = version.clone();
    tokio::task::spawn_blocking(move || run_vp(&["env", "default", &v]))
        .await
        .map_err(|e| ServiceError::Shell(format!("Task join error: {}", e)))??;
    info!("[vp] Default Node.js set to {}", version);
    Ok(())
}

/// Pins a Node.js version for a project directory via `vp env pin <version>`.
pub async fn env_pin(version: String, project_path: PathBuf) -> Result<()> {
    let v = version.clone();
    let path = project_path.clone();
    tokio::task::spawn_blocking(move || {
        let mut cmd = vp_cmd()?;
        cmd.args(["env", "pin", &v]);
        cmd.current_dir(&path);

        let output = cmd
            .output()
            .map_err(|e| ServiceError::Shell(format!("Failed to execute vp: {}", e)))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(ServiceError::Shell(format!(
                "vp env pin failed: {}",
                stderr.trim()
            )));
        }
        Ok(())
    })
    .await
    .map_err(|e| ServiceError::Shell(format!("Task join error: {}", e)))??;
    info!(
        "[vp] Pinned Node.js {} in {}",
        version,
        project_path.display()
    );
    Ok(())
}

/// Upgrades vp to the latest version via `vp upgrade`.
pub async fn upgrade() -> Result<()> {
    tokio::task::spawn_blocking(|| run_vp(&["upgrade"]))
        .await
        .map_err(|e| ServiceError::Shell(format!("Task join error: {}", e)))??;
    info!("[vp] Upgraded to latest version");
    Ok(())
}

/// Removes vp and all related data via `vp implode -y`.
pub async fn remove() -> Result<()> {
    tokio::task::spawn_blocking(|| run_vp(&["implode", "-y"]))
        .await
        .map_err(|e| ServiceError::Shell(format!("Task join error: {}", e)))??;
    info!("[vp] Removed via implode");
    Ok(())
}

/// Ensures vp shims are set up via `vp env setup --env-only`.
pub async fn ensure_shims() -> Result<()> {
    tokio::task::spawn_blocking(|| run_vp(&["env", "setup", "--env-only"]))
        .await
        .map_err(|e| ServiceError::Shell(format!("Task join error: {}", e)))??;
    debug!("[vp] Shims configured");
    Ok(())
}

/// Installs vp using the official installer script from viteplus.dev.
///
/// Downloads the script to a temp file and executes it with CI=1
/// to auto-enable Node.js version management without interactive prompts.
pub async fn install() -> Result<()> {
    if let Some(binary) = vp_executable() {
        info!("[vp] Already installed at {}", binary.display());
        return Ok(());
    }

    info!("[vp] Installing via official installer...");

    tokio::task::spawn_blocking(|| {
        #[cfg(not(windows))]
        {
            install_unix()
        }
        #[cfg(windows)]
        {
            install_windows()
        }
    })
    .await
    .map_err(|e| ServiceError::Shell(format!("Task join error: {}", e)))??;

    match vp_executable() {
        Some(binary) => info!("[vp] Installation complete: {}", binary.display()),
        None => warn!("[vp] Installer finished but vp is not on the user's PATH"),
    }
    Ok(())
}

#[cfg(not(windows))]
fn install_unix() -> Result<()> {
    let installer_url = "https://viteplus.dev/install.sh";

    // Download the installer script
    let output = silent_cmd("curl")
        .args(["-fsSL", installer_url])
        .output()
        .map_err(|e| ServiceError::Shell(format!("Failed to download installer: {}", e)))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(ServiceError::Shell(format!(
            "Failed to download vp installer: {}",
            stderr.trim()
        )));
    }

    // Write to temp file
    let tmp_path = std::env::temp_dir().join("vp-install.sh");
    std::fs::write(&tmp_path, &output.stdout)
        .map_err(|e| ServiceError::Shell(format!("Failed to write installer: {}", e)))?;

    // Execute with CI=1 to skip interactive prompts and auto-enable Node.js management
    let result = silent_cmd("bash")
        .arg(&tmp_path)
        .env("CI", "1")
        .output()
        .map_err(|e| ServiceError::Shell(format!("Failed to run installer: {}", e)));

    let _ = std::fs::remove_file(&tmp_path);
    let result = result?;

    if !result.status.success() {
        let stderr = String::from_utf8_lossy(&result.stderr);
        let stdout = String::from_utf8_lossy(&result.stdout);
        return Err(ServiceError::Shell(format!(
            "vp installer failed:\n{}{}",
            stdout.trim(),
            stderr.trim()
        )));
    }

    let stdout = String::from_utf8_lossy(&result.stdout);
    for line in stdout.lines() {
        info!("[vp] {}", line);
    }

    Ok(())
}

#[cfg(windows)]
fn install_windows() -> Result<()> {
    let result = silent_cmd("powershell")
        .args([
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            "irm https://vite.plus/ps1 | iex",
        ])
        .env("CI", "1")
        .output()
        .map_err(|e| ServiceError::Shell(format!("Failed to run installer: {}", e)))?;

    if !result.status.success() {
        let stderr = String::from_utf8_lossy(&result.stderr);
        return Err(ServiceError::Shell(format!(
            "vp installer failed: {}",
            stderr.trim()
        )));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_upgrade_check_handles_both_arrow_styles() {
        assert_eq!(
            parse_upgrade_check("Update available: 0.1.10 → 0.1.11"),
            (Some("0.1.11".to_string()), true)
        );
        // ASCII arrow must parse too (regression: it used to return the whole line).
        assert_eq!(
            parse_upgrade_check("Update available: 0.1.10 -> 0.1.11"),
            (Some("0.1.11".to_string()), true)
        );
    }

    #[test]
    fn parse_upgrade_check_reports_up_to_date() {
        assert_eq!(
            parse_upgrade_check("vite-plus is up to date"),
            (None, false)
        );
    }

    #[test]
    fn parse_upgrade_check_found_prefix() {
        assert_eq!(
            parse_upgrade_check("found vite-plus@0.2.0 available"),
            (Some("0.2.0".to_string()), true)
        );
    }
}
