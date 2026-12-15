use super::error::{ProjectError, Result};
use super::generation::process::{CommandRunner, SpawningCommands};
use crate::infra::{
    command::silent_cmd, download::download_verified, error::InfraError, http, set_executable,
};
use std::env::{self, consts::EXE_SUFFIX};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

#[derive(serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum RustAction {
    Prepare,
    Update,
    InstallDeveloperTools,
}

#[derive(Debug, PartialEq, Eq, serde::Serialize, specta::Type)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum RustStatus {
    Ready,
    MissingXcodeTools,
    MissingCc,
    MissingMsvc,
    UpdateAvailable { minimum: String },
    SelectionRequired { minimum: String },
}

fn cargo_home() -> Result<PathBuf> {
    env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| dirs::home_dir().map(|p| p.join(".cargo")))
        .ok_or_else(|| ProjectError::InvalidInput("Cannot locate Cargo home".into()))
}

fn find_rustup(home: &Path, path: &OsStr) -> Option<PathBuf> {
    let paths =
        std::iter::once(home.join("bin")).chain(env::split_paths(path).filter(|p| p.is_absolute()));
    which::which_in("rustup", Some(env::join_paths(paths).ok()?), home).ok()
}

fn parse_digest(text: &str) -> Result<&str> {
    text.split_whitespace()
        .next()
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(|| InfraError::Download("Invalid SHA-256 digest".into()).into())
}

async fn install_rustup(home: &Path) -> Result<PathBuf> {
    let filename = format!("rustup-init{EXE_SUFFIX}");
    let url = format!(
        "https://static.rust-lang.org/rustup/dist/{}/{filename}",
        env!("FADOGEN_TARGET")
    );
    let client = http::api_client()?;
    let checksum =
        http::send_validated(client.get(format!("{url}.sha256")), "rustup-init checksum")
            .await?
            .text()
            .await
            .map_err(|e| InfraError::Download(e.to_string()))?;
    let temp = tempfile::tempdir()?;
    let installer = temp.path().join(filename);
    download_verified(&url, &installer, parse_digest(&checksum)?).await?;
    set_executable(&installer)?;
    let mut cmd = silent_cmd(installer);
    cmd.current_dir(temp.path()).env("CARGO_HOME", home).args([
        "-y",
        "--no-modify-path",
        "--default-toolchain",
        "stable",
    ]);
    SpawningCommands.run(cmd, "rustup-init", None).await?;
    Ok(home.join("bin").join(format!("rustup{EXE_SUFFIX}")))
}

async fn missing_linker() -> Option<RustStatus> {
    if cfg!(windows) {
        return (!has_msvc_linker().await).then_some(RustStatus::MissingMsvc);
    }
    let (program, argument, missing) = if cfg!(target_os = "macos") {
        ("/usr/bin/xcode-select", "-p", RustStatus::MissingXcodeTools)
    } else {
        ("cc", "--version", RustStatus::MissingCc)
    };
    let available = crate::infra::command::silent_async_cmd(program)
        .arg(argument)
        .output()
        .await
        .is_ok_and(|o| o.status.success());
    (!available).then_some(missing)
}

async fn has_msvc_linker() -> bool {
    let program_files =
        env::var_os("ProgramFiles(x86)").unwrap_or_else(|| r"C:\Program Files (x86)".into());
    let vswhere =
        PathBuf::from(program_files).join(r"Microsoft Visual Studio\Installer\vswhere.exe");
    let arch = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x64"
    };
    let pattern = format!(r"VC\Tools\MSVC\*\bin\Host*\{arch}\link.exe");
    crate::infra::command::silent_async_cmd(vswhere)
        .args(["-products", "*", "-utf8", "-find", &pattern])
        .output()
        .await
        .is_ok_and(|o| {
            o.status.success()
                && String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .any(|p| Path::new(p).is_file())
        })
}

pub async fn prepare(root: &Path, action: RustAction) -> Result<RustStatus> {
    static INSTALL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _guard = INSTALL.lock().await;
    #[cfg(target_os = "macos")]
    if matches!(action, RustAction::InstallDeveloperTools) {
        let mut cmd = silent_cmd("/usr/bin/xcode-select");
        cmd.arg("--install");
        SpawningCommands
            .run(cmd, "xcode-select --install", None)
            .await?;
        return Ok(RustStatus::MissingXcodeTools);
    }
    if let Some(status) = missing_linker().await {
        return Ok(status);
    }
    let home = cargo_home()?;
    let rustup = match find_rustup(&home, &env::var_os("PATH").unwrap_or_default()) {
        Some(path) => path,
        None => install_rustup(&home).await?,
    };
    prepare_toolchain(root, &rustup, action, &SpawningCommands).await
}

async fn read_manifest(path: &Path) -> Result<toml::Table> {
    tokio::fs::read_to_string(path)
        .await?
        .parse::<toml::Table>()
        .map_err(|e| ProjectError::InvalidInput(e.to_string()))
}

async fn prepare_toolchain(
    root: &Path,
    rustup: &Path,
    action: RustAction,
    runner: &impl CommandRunner,
) -> Result<RustStatus> {
    let run = async |args: &[&str]| {
        let mut cmd = silent_cmd(rustup);
        cmd.current_dir(root).args(args);
        runner.run(cmd, "rustup", None).await
    };
    run(&["toolchain", "install", "--no-update", "--no-self-update"]).await?;
    let manifest = read_manifest(&root.join("Cargo.toml")).await?;
    let floor = manifest.get("package").and_then(|p| p.get("rust-version"));
    let workspace;
    let minimum = if floor
        .and_then(|v| v.get("workspace"))
        .and_then(toml::Value::as_bool)
        == Some(true)
    {
        let cargo = run(&["which", "cargo"]).await?;
        let mut cmd = silent_cmd(cargo.trim());
        cmd.current_dir(root)
            .args(["locate-project", "--workspace", "--message-format", "plain"]);
        let path = runner.run(cmd, "cargo locate-project", None).await?;
        workspace = read_manifest(Path::new(path.trim())).await?;
        Some(
            workspace
                .get("workspace")
                .and_then(|w| w.get("package"))
                .and_then(|p| p.get("rust-version"))
                .and_then(toml::Value::as_str)
                .ok_or_else(|| {
                    ProjectError::InvalidInput("Missing workspace.package.rust-version".into())
                })?,
        )
    } else {
        floor.and_then(toml::Value::as_str)
    };
    if let Some(minimum) = minimum {
        let insufficient = async || -> Result<bool> {
            let compiler = run(&["which", "rustc"]).await?;
            let mut cmd = silent_cmd(compiler.trim());
            cmd.arg("--version");
            let version = runner.run(cmd, "rustc --version", None).await?;
            Ok(versions::required_update(minimum, &version).is_some())
        };
        if insufficient().await? {
            let active = run(&["show", "active-toolchain"]).await?;
            if versions::is_rolling(&active) {
                if !matches!(action, RustAction::Update) {
                    return Ok(RustStatus::UpdateAvailable {
                        minimum: minimum.into(),
                    });
                }
                run(&["update"]).await?;
                if !insufficient().await? {
                    return Ok(RustStatus::Ready);
                }
            }
            return Ok(RustStatus::SelectionRequired {
                minimum: minimum.into(),
            });
        }
    }
    Ok(RustStatus::Ready)
}

mod versions;

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[tokio::test]
    async fn applies_the_project_override_before_checking_the_active_compiler() {
        use crate::domain::projects::generation::scripted_commands::ScriptedCommands;
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("Cargo.toml"),
            "[package]\nrust-version='1.100'",
        )
        .unwrap();
        let runner = ScriptedCommands::new()
            .ok("")
            .ok("/tools/rustc\n")
            .ok("rustc 1.99.0 (abc)")
            .ok("stable-x86_64-unknown-linux-gnu (default)");
        let status = prepare_toolchain(
            dir.path(),
            Path::new("/tools/rustup"),
            RustAction::Prepare,
            &runner,
        )
        .await
        .unwrap();
        assert_eq!(
            status,
            RustStatus::UpdateAvailable {
                minimum: "1.100".into()
            }
        );
        let calls = runner.calls();
        assert_eq!(calls[0].current_dir.as_deref(), Some(dir.path()));
        assert_eq!(
            calls[0].args,
            ["toolchain", "install", "--no-update", "--no-self-update"]
        );
        assert_eq!(calls[1].args, ["which", "rustc"]);
        assert_eq!(calls[2].program, "/tools/rustc");
        assert_eq!(calls[2].args, ["--version"]);
    }

    #[tokio::test]
    async fn inherited_floor_and_pinned_compiler_require_a_selection_change() {
        use crate::domain::projects::generation::scripted_commands::ScriptedCommands;
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("app");
        fs::create_dir(&package).unwrap();
        let workspace = dir.path().join("Cargo.toml");
        fs::write(&workspace, "[workspace.package]\nrust-version='1.99'").unwrap();
        fs::write(
            package.join("Cargo.toml"),
            "[package]\nrust-version.workspace=true",
        )
        .unwrap();
        let runner = ScriptedCommands::new()
            .ok("")
            .ok("/tools/cargo")
            .ok(workspace.to_str().unwrap())
            .ok("/tools/rustc")
            .ok("rustc 1.95.0")
            .ok("1.95.0-x86_64-unknown-linux-gnu (default)");
        let status = prepare_toolchain(
            &package,
            Path::new("/tools/rustup"),
            RustAction::Update,
            &runner,
        )
        .await
        .unwrap();
        assert_eq!(
            status,
            RustStatus::SelectionRequired {
                minimum: "1.99".into()
            }
        );
        let calls = runner.calls();
        assert_eq!(
            calls[2].args,
            ["locate-project", "--workspace", "--message-format", "plain"]
        );
        assert_eq!(calls[2].current_dir.as_ref(), Some(&package));
        assert!(
            !calls
                .iter()
                .any(|call| call.args.first().is_some_and(|arg| arg == "update"))
        );
    }

    #[test]
    fn published_checksum_must_be_a_full_digest() {
        let hash = "ab".repeat(32);
        assert_eq!(
            parse_digest(&format!("{hash}  rustup-init\n")).unwrap(),
            hash
        );
        assert!(parse_digest("bad  rustup-init").is_err());
        assert!(parse_digest(&"z".repeat(64)).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn prefers_cargo_home_and_skips_relative_search_paths() {
        use crate::shared::test_exec::write_executable;
        let home = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let path = std::env::join_paths([Path::new("."), other.path()]).unwrap();
        let candidate = other.path().join("rustup");
        write_executable(&candidate, "#!/bin/sh\nexit 0", 0o755);
        assert_eq!(find_rustup(home.path(), &path), Some(candidate));
        let local = home.path().join("bin/rustup");
        fs::create_dir(home.path().join("bin")).unwrap();
        write_executable(&local, "#!/bin/sh\nexit 0", 0o755);
        assert_eq!(find_rustup(home.path(), &path), Some(local));
    }

    #[tokio::test]
    #[ignore = "Hosted bench with isolated HOME, CARGO_HOME, RUSTUP_HOME and PATH"]
    async fn rust_bootstrap_builds_with_the_system_linker() {
        let home = cargo_home().unwrap();
        assert!(find_rustup(&home, &std::env::var_os("PATH").unwrap()).is_none());
        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        fs::create_dir(root.join("src")).unwrap();
        fs::write(
            root.join("Cargo.toml"),
            "[package]\nname='probe'\nversion='0.1.0'\nedition='2024'\nrust-version='1.85'\n",
        )
        .unwrap();
        fs::write(
            root.join("src/main.rs"),
            "fn main() { println!(\"linked\"); }",
        )
        .unwrap();
        fs::write(
            root.join("rust-toolchain.toml"),
            "[toolchain]\nchannel='stable'\nprofile='minimal'\n",
        )
        .unwrap();
        assert_eq!(
            prepare(root, RustAction::Prepare).await.unwrap(),
            RustStatus::Ready
        );
        let mut cargo = silent_cmd(home.join("bin").join(format!("cargo{EXE_SUFFIX}")));
        cargo.current_dir(root).args(["run", "--offline"]);
        assert_eq!(
            SpawningCommands
                .run(cargo, "cargo run", None)
                .await
                .unwrap()
                .trim(),
            "linked"
        );
    }
}
