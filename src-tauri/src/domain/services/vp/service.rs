//! Vite+ service, subprocess wrappers around the `vp` CLI.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

use log::{debug, info, warn};

use super::model::{VpComponent, VpEnvList, VpEnvListRemote, VpStatus, VpUpdate};
use crate::domain::services::error::{Result, ServiceError};
use crate::infra::command::{silent_cmd, strip_ansi};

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
    crate::domain::shell::login_shell_var(
        &crate::domain::shell::login_shell(),
        "-ilc",
        "PATH",
        std::time::Duration::from_secs(10),
    )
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
/// in, so the shims it manages resolve for its subprocesses. `NO_COLOR` asks vp
/// and the tools it runs for plain output; callers still pass what they show
/// through `strip_ansi`, since a tool may color anyway.
pub fn vp_cmd() -> Result<Command> {
    let binary = vp_executable()
        .ok_or_else(|| ServiceError::NotInstalled(super::model::DISPLAY_NAME.into()))?;
    Ok(vp_cmd_at(&binary))
}

/// The vp Command of an already located executable.
pub fn vp_cmd_at(binary: &Path) -> Command {
    let mut cmd = silent_cmd(binary);
    cmd.env("NO_COLOR", "1");

    // Uses the platform path separator (`:` on Unix, `;` on Windows).
    if let (Some(bin_dir), Some(path)) = (binary.parent(), std::env::var_os("PATH")) {
        let mut entries = vec![bin_dir.to_path_buf()];
        entries.extend(std::env::split_paths(&path));
        if let Ok(joined) = std::env::join_paths(entries) {
            cmd.env("PATH", joined);
        }
    }

    cmd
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
        let stderr = strip_ansi(&String::from_utf8_lossy(&output.stderr));
        return Err(ServiceError::Shell(format!(
            "vp {} failed (exit {}): {}",
            args.join(" "),
            output.status.code().unwrap_or(-1),
            stderr.trim()
        )));
    }

    Ok(strip_ansi(&String::from_utf8_lossy(&output.stdout)))
}

/// Gets the vp installation status from local data only (`vp --version`).
///
/// The network-bound update check lives in [`check_update`] so it never blocks
/// the page render.
pub async fn get_status() -> VpStatus {
    match run_vp_blocking(vec!["--version".into()]).await {
        Ok(output) => {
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
        Err(ServiceError::NotInstalled(_)) => VpStatus::Missing,
        Err(e) => {
            warn!("[vp] Failed to get version: {}", e);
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
        match run_vp_blocking(vec!["upgrade".into(), "--check".into()]).await {
            Ok(output) => parse_upgrade_check(&output),
            Err(ServiceError::NotInstalled(_)) => (None, false),
            Err(e) => {
                warn!("[vp] upgrade --check failed: {}", e);
                (None, false)
            }
        };

    VpUpdate {
        latest_version,
        update_available,
    }
}

/// Parses `vp upgrade --check` output for update info.
///
/// vite-plus prints `found vite-plus@<found> (current: <current>)` on every
/// check, so the found version only counts as an update when it differs from
/// the current one. Older releases print `Update available: <a> → <b>`.
fn parse_upgrade_check(output: &str) -> (Option<String>, bool) {
    for line in output.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.split("found vite-plus@").nth(1) {
            let found = rest.split_whitespace().next().unwrap_or_default();
            let current = rest
                .split_once("(current: ")
                .and_then(|(_, tail)| tail.strip_suffix(')'))
                .map(str::trim);
            return match current {
                Some(current) if current == found => (None, false),
                _ => (Some(found.to_string()), true),
            };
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

/// Runs a vp command on a blocking thread and returns its stdout.
async fn run_vp_blocking(args: Vec<String>) -> Result<String> {
    tokio::task::spawn_blocking(move || {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        run_vp(&args)
    })
    .await
    .map_err(|e| ServiceError::Shell(format!("Task join error: {}", e)))?
}

/// Runs a vp command whose output is only meaningful when vp is installed:
/// a missing vp yields the fallback instead of an error.
async fn run_vp_or<T>(args: &[&str], missing: T, parse: fn(&str) -> Result<T>) -> Result<T> {
    let args = args.iter().map(|arg| (*arg).to_string()).collect();
    match run_vp_blocking(args).await {
        Ok(output) => parse(&output),
        Err(ServiceError::NotInstalled(_)) => Ok(missing),
        Err(e) => Err(e),
    }
}

/// Lists locally installed Node.js and package-manager versions via
/// `vp env list --json`. Everything is empty when vp is not installed.
pub async fn env_list() -> Result<VpEnvList> {
    run_vp_or(
        &["env", "list", "--json"],
        VpEnvList::default(),
        parse_env_list,
    )
    .await
}

/// Parses `vp env list --json`.
fn parse_env_list(output: &str) -> Result<VpEnvList> {
    serde_json::from_str(output)
        .map_err(|e| ServiceError::Shell(format!("Failed to parse vp env list output: {}", e)))
}

/// Lists the Node.js and package-manager versions available from the
/// registries via `vp env list-remote --json`, newest first. Everything is
/// empty when vp is not installed.
pub async fn env_list_remote() -> Result<VpEnvListRemote> {
    run_vp_or(
        &["env", "list-remote", "--json", "--sort", "desc"],
        VpEnvListRemote::default(),
        parse_env_list_remote,
    )
    .await
}

/// Parses `vp env list-remote --json`.
fn parse_env_list_remote(output: &str) -> Result<VpEnvListRemote> {
    serde_json::from_str(output).map_err(|e| {
        ServiceError::Shell(format!("Failed to parse vp env list-remote output: {}", e))
    })
}

/// Installs one version via `vp env install <spec>`.
pub async fn env_install(component: VpComponent, version: &str) -> Result<()> {
    run_vp_blocking(vec![
        "env".into(),
        "install".into(),
        component.spec(version),
    ])
    .await?;
    info!("[vp] Installed {}", component.spec(version));
    Ok(())
}

/// Uninstalls one version via `vp env uninstall <spec>`.
pub async fn env_uninstall(component: VpComponent, version: &str) -> Result<()> {
    run_vp_blocking(vec![
        "env".into(),
        "uninstall".into(),
        component.spec(version),
    ])
    .await?;
    info!("[vp] Uninstalled {}", component.spec(version));
    Ok(())
}

/// Sets the global default of a component via `vp env default <spec>`.
pub async fn env_default(component: VpComponent, version: &str) -> Result<()> {
    run_vp_blocking(vec![
        "env".into(),
        "default".into(),
        component.spec(version),
    ])
    .await?;
    info!("[vp] Default set to {}", component.spec(version));
    Ok(())
}

/// The `vp env` commands that replace `from` with `to`: install the new
/// version, carry an explicit default over to it, then uninstall the old one.
fn update_plan(
    component: VpComponent,
    from: &str,
    to: &str,
    from_is_default: bool,
) -> Vec<Vec<String>> {
    let mut plan = vec![vec![
        "env".to_string(),
        "install".to_string(),
        component.spec(to),
    ]];
    if from_is_default {
        plan.push(vec![
            "env".to_string(),
            "default".to_string(),
            component.spec(to),
        ]);
    }
    plan.push(vec![
        "env".to_string(),
        "uninstall".to_string(),
        component.spec(from),
    ]);
    plan
}

/// Replaces an installed version with a newer one of the same component,
/// keeping it the default when it was. Stops at the first failing step, so a
/// failed install leaves the old version untouched.
pub async fn env_update(component: VpComponent, from: &str, to: &str) -> Result<()> {
    let installed = env_list().await?;
    let versions = match component {
        VpComponent::Node => &installed.node,
        VpComponent::Npm => &installed.package_managers.npm,
        VpComponent::Pnpm => &installed.package_managers.pnpm,
        VpComponent::Yarn => &installed.package_managers.yarn,
        VpComponent::Bun => &installed.package_managers.bun,
    };
    let from_is_default = versions.iter().any(|v| v.version == from && v.default);

    for args in update_plan(component, from, to, from_is_default) {
        run_vp_blocking(args).await?;
    }
    info!("[vp] Updated {} to {}", component.spec(from), to);
    Ok(())
}

/// Clears the global default of a component via
/// `vp env default --unset <scope>`.
pub async fn env_unset_default(component: VpComponent) -> Result<()> {
    run_vp_blocking(vec![
        "env".into(),
        "default".into(),
        "--unset".into(),
        component.scope().into(),
    ])
    .await?;
    info!("[vp] Default cleared for {}", component.scope());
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
    run_vp_blocking(vec!["upgrade".into()]).await?;
    info!("[vp] Upgraded to latest version");
    Ok(())
}

/// Removes vp and all related data via `vp implode -y`.
pub async fn remove() -> Result<()> {
    run_vp_blocking(vec!["implode".into(), "-y".into()]).await?;
    info!("[vp] Removed via implode");
    Ok(())
}

/// Ensures vp shims are set up via `vp env setup --env-only`.
pub async fn ensure_shims() -> Result<()> {
    run_vp_blocking(vec!["env".into(), "setup".into(), "--env-only".into()]).await?;
    debug!("[vp] Shims configured");
    Ok(())
}

/// Installs vp using the official installer script from viteplus.dev.
///
/// Downloads the script into a private temporary directory and executes it with CI=1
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

    let installer = prepare_installer(&std::env::temp_dir(), &output.stdout)
        .map_err(|e| ServiceError::Shell(format!("Failed to write installer: {}", e)))?;

    // Execute with CI=1 to skip interactive prompts and auto-enable Node.js management
    let result = silent_cmd("bash")
        .arg(installer.script())
        .env("CI", "1")
        .output()
        .map_err(|e| ServiceError::Shell(format!("Failed to run installer: {}", e)))?;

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

/// The vp installer script, alone in a directory only the user can reach.
///
/// The script sources an `install-legacy.sh` found next to it, so it must
/// never sit in a shared directory. The directory goes away with this value.
#[cfg(not(windows))]
struct PreparedInstaller {
    dir: tempfile::TempDir,
}

#[cfg(not(windows))]
impl PreparedInstaller {
    const SCRIPT: &str = "install.sh";

    fn script(&self) -> PathBuf {
        self.dir.path().join(Self::SCRIPT)
    }
}

/// Writes the installer script into a new private directory under `base`.
#[cfg(not(windows))]
fn prepare_installer(base: &Path, contents: &[u8]) -> std::io::Result<PreparedInstaller> {
    use std::os::unix::fs::PermissionsExt;

    let installer = PreparedInstaller {
        dir: tempfile::Builder::new()
            .prefix("vp-install-")
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir_in(base)?,
    };
    std::fs::write(installer.script(), contents)?;
    Ok(installer)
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

    #[cfg(unix)]
    #[test]
    fn installer_is_prepared_in_a_fresh_directory_that_ignores_planted_files() {
        let base = tempfile::tempdir().unwrap();
        let witness = base.path().join("witness");
        std::fs::write(&witness, "untouched").unwrap();
        std::os::unix::fs::symlink(&witness, base.path().join("vp-install.sh")).unwrap();
        std::fs::write(base.path().join("install-legacy.sh"), "planted").unwrap();

        let installer = prepare_installer(base.path(), b"echo installer").unwrap();

        assert_eq!(std::fs::read_to_string(&witness).unwrap(), "untouched");
        let script = installer.script();
        let dir = script.parent().unwrap();
        assert_eq!(dir.parent(), Some(base.path()));
        let entries: Vec<PathBuf> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        assert_eq!(std::fs::read(&script).unwrap(), b"echo installer");
        assert_eq!(entries, vec![script]);
    }

    #[cfg(unix)]
    #[test]
    fn installer_directory_is_private_to_the_user() {
        use std::os::unix::fs::PermissionsExt;

        let base = tempfile::tempdir().unwrap();
        let installer = prepare_installer(base.path(), b"").unwrap();

        let script = installer.script();
        let dir = script.parent().unwrap();
        let mode = std::fs::metadata(dir).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
    }

    #[cfg(unix)]
    #[test]
    fn each_installer_preparation_gets_its_own_directory_removed_on_release() {
        let base = tempfile::tempdir().unwrap();
        let first = prepare_installer(base.path(), b"").unwrap();
        let second = prepare_installer(base.path(), b"").unwrap();
        let first_dir = first.script().parent().unwrap().to_path_buf();
        let second_dir = second.script().parent().unwrap().to_path_buf();
        assert_ne!(first_dir, second_dir);

        drop(first);
        assert!(!first_dir.exists());
        assert!(second_dir.exists());
        drop(second);
        assert!(!second_dir.exists());
    }

    #[test]
    fn vp_commands_ask_for_uncolored_output() {
        let cmd = vp_cmd_at(Path::new("/opt/vp/bin/vp"));
        let no_color = cmd
            .get_envs()
            .find(|(key, _)| *key == "NO_COLOR")
            .and_then(|(_, value)| value);
        assert_eq!(no_color, Some(std::ffi::OsStr::new("1")));
    }

    /// `vp env list --json` as printed by vite-plus 0.3.1.
    const ENV_LIST_0_3_1: &str = r#"{
  "node": [
    { "version": "24.21.0", "current": true, "default": false }
  ],
  "package_managers": {
    "bun": [{ "version": "1.3.14", "current": true, "default": false }],
    "npm": [],
    "pnpm": [{ "version": "10.33.0", "current": false, "default": false }],
    "yarn": []
  }
}"#;

    /// `vp env list-remote --json` as printed by vite-plus 0.3.1, trimmed to
    /// a couple of versions per component.
    const ENV_LIST_REMOTE_0_3_1: &str = r#"{
  "node": [
    { "version": "26.8.2", "lts": null, "latest": true, "latest_lts": false,
      "installed": false, "current": false, "default": false },
    { "version": "24.21.0", "lts": "Krypton", "latest": false, "latest_lts": true,
      "installed": true, "current": true, "default": false }
  ],
  "package_managers": {
    "bun": [{ "version": "1.4.2", "latest": true, "installed": false,
              "current": false, "default": false }],
    "npm": [{ "version": "12.0.2", "latest": true, "installed": false,
              "current": false, "default": false }],
    "pnpm": [{ "version": "12.4.1", "latest": true, "installed": false,
               "current": false, "default": false },
             { "version": "12.4.0", "latest": false, "installed": false,
               "current": false, "default": false }],
    "yarn": [{ "version": "4.18.0", "latest": true, "installed": false,
               "current": false, "default": false }]
  }
}"#;

    #[test]
    fn env_list_remote_reads_node_and_every_package_manager() {
        let remote = parse_env_list_remote(ENV_LIST_REMOTE_0_3_1).unwrap();
        assert_eq!(remote.node.len(), 2);
        assert_eq!(remote.node[0].version, "26.8.2");
        assert_eq!(remote.node[0].lts, None);
        assert!(remote.node[0].latest);
        assert_eq!(remote.node[1].lts.as_deref(), Some("Krypton"));
        assert!(!remote.node[1].latest);
        assert_eq!(remote.package_managers.bun[0].version, "1.4.2");
        assert!(remote.package_managers.bun[0].latest);
        assert_eq!(remote.package_managers.npm[0].version, "12.0.2");
        // Package managers carry no LTS codename.
        assert_eq!(remote.package_managers.pnpm[1].lts, None);
        assert!(!remote.package_managers.pnpm[1].latest);
        assert_eq!(remote.package_managers.yarn[0].version, "4.18.0");
    }

    #[test]
    fn env_list_reads_node_and_every_package_manager() {
        let installed = parse_env_list(ENV_LIST_0_3_1).unwrap();
        assert_eq!(installed.node.len(), 1);
        assert_eq!(installed.node[0].version, "24.21.0");
        assert!(!installed.node[0].default);
        assert_eq!(installed.package_managers.bun[0].version, "1.3.14");
        assert_eq!(installed.package_managers.pnpm[0].version, "10.33.0");
        assert!(installed.package_managers.npm.is_empty());
        assert!(installed.package_managers.yarn.is_empty());
    }

    #[test]
    fn env_list_reads_an_explicit_default() {
        let output = r#"{"node": [], "package_managers": {"bun": [], "npm": [], "yarn": [],
          "pnpm": [{"version": "10.33.0", "current": false, "default": true}]}}"#;
        let installed = parse_env_list(output).unwrap();
        assert!(installed.package_managers.pnpm[0].default);
    }

    /// vp's `current` flag depends on the working directory, so the model
    /// does not carry it; a family vp does not manage yet is ignored.
    #[test]
    fn env_list_ignores_fields_and_families_outside_the_model() {
        let output = r#"{"node": [], "package_managers": {"bun": [], "npm": [], "yarn": [], "pnpm": [],
          "deno": [{"version": "2.0.0", "current": false, "default": false}]}}"#;
        assert!(parse_env_list(output).is_ok());
    }

    /// Bare versions select Node.js; package managers use `name@version`, as
    /// documented by `vp env install --help`.
    #[test]
    fn component_spec_follows_the_vp_selector_syntax() {
        assert_eq!(VpComponent::Node.spec("24.21.0"), "24.21.0");
        assert_eq!(VpComponent::Pnpm.spec("10.33.0"), "pnpm@10.33.0");
        assert_eq!(VpComponent::Bun.spec("1.4.2"), "bun@1.4.2");
    }

    /// `vp env default --unset <scope>` takes the component's family name.
    #[test]
    fn component_scope_matches_the_vp_family_names() {
        assert_eq!(VpComponent::Node.scope(), "node");
        assert_eq!(VpComponent::Yarn.scope(), "yarn");
    }

    #[test]
    fn component_serializes_as_the_lowercase_family_name() {
        assert_eq!(serde_json::to_string(&VpComponent::Npm).unwrap(), "\"npm\"");
        assert_eq!(
            serde_json::from_str::<VpComponent>("\"bun\"").unwrap(),
            VpComponent::Bun
        );
    }

    /// Updating replaces the old version: install the new one, carry the
    /// explicit default over, then uninstall the old one.
    #[test]
    fn update_plan_replaces_a_default_version_and_keeps_it_default() {
        let plan = update_plan(VpComponent::Pnpm, "10.33.0", "10.34.5", true);
        assert_eq!(
            plan,
            vec![
                vec!["env", "install", "pnpm@10.34.5"],
                vec!["env", "default", "pnpm@10.34.5"],
                vec!["env", "uninstall", "pnpm@10.33.0"],
            ]
        );
    }

    #[test]
    fn update_plan_does_not_touch_the_default_of_a_non_default_version() {
        let plan = update_plan(VpComponent::Node, "24.20.0", "24.21.0", false);
        assert_eq!(
            plan,
            vec![
                vec!["env", "install", "24.21.0"],
                vec!["env", "uninstall", "24.20.0"],
            ]
        );
    }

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

    /// vite-plus 0.3.1 prints the found version even when it is the current
    /// one; that must not read as an available update.
    #[test]
    fn parse_upgrade_check_ignores_a_found_version_equal_to_the_current_one() {
        let output = "info: checking for updates...\ninfo: found vite-plus@0.3.1 (current: 0.3.1)\n\n✓ Already up to date (0.3.1)\n";
        assert_eq!(parse_upgrade_check(output), (None, false));
    }

    #[test]
    fn parse_upgrade_check_reports_a_found_version_newer_than_the_current_one() {
        let output = "info: found vite-plus@0.3.2 (current: 0.3.1)\n";
        assert_eq!(
            parse_upgrade_check(output),
            (Some("0.3.2".to_string()), true)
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
