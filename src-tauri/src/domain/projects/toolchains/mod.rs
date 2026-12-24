pub mod go;
pub mod inventory;
pub mod laravel;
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

impl RustStatus {
    /// The error that stops a build this toolchain cannot do.
    pub(crate) fn ready(self) -> Result<()> {
        Err(match self {
            Self::Ready => return Ok(()),
            Self::MissingXcodeTools => ProjectError::RustMissingXcodeTools,
            Self::MissingCc => ProjectError::RustMissingCc,
            Self::MissingMsvc => ProjectError::RustMissingMsvc,
            Self::UpdateAvailable { minimum } => ProjectError::RustOutdated { minimum },
            Self::SelectionRequired { minimum } => ProjectError::RustSelectionRequired { minimum },
        })
    }
}

pub(crate) fn cargo_home() -> Result<PathBuf> {
    env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| dirs::home_dir().map(|p| p.join(".cargo")))
        .ok_or_else(|| ProjectError::InvalidInput("Cannot locate Cargo home".into()))
}

/// Looks for a Rust program in the order the processes of a project get it.
fn find_tool(name: &str, home: &Path, path: &OsStr) -> Option<PathBuf> {
    let paths =
        std::iter::once(home.join("bin")).chain(env::split_paths(path).filter(|p| p.is_absolute()));
    which::which_in(name, Some(env::join_paths(paths).ok()?), home).ok()
}

/// Whether the Rust installed without rustup, by Homebrew or by a
/// distribution, builds the project. Such a compiler reads no
/// `rust-toolchain.toml`, so a release named there counts as the oldest one
/// the project accepts, and a channel it cannot stand for leaves the choice
/// to rustup.
async fn system_rust_fits(
    root: &Path,
    home: &Path,
    path: &OsStr,
    runner: &impl CommandRunner,
) -> Result<bool> {
    let (Some(_), Some(rustc)) = (
        find_tool("cargo", home, path),
        find_tool("rustc", home, path),
    ) else {
        return Ok(false);
    };
    let release = match manifest::selection(root).await? {
        manifest::Selection::Any => None,
        manifest::Selection::Release(release) => Some(release),
        manifest::Selection::Rustup => return Ok(false),
    };
    let edition = match manifest::edition(root).await? {
        Some(edition) => match versions::edition_floor(&edition) {
            Some(floor) => Some(floor.to_owned()),
            None => return Ok(false),
        },
        None => None,
    };
    let mut cmd = silent_cmd(rustc);
    cmd.current_dir(root).arg("--version");
    // The shim of a version manager that selects no Rust answers an error.
    let Ok(version) = runner.run(cmd, "rustc --version", None).await else {
        return Ok(false);
    };
    let floors = [manifest::minimum(root).await?, edition, release];
    Ok(versions::release(&version).is_some()
        && floors
            .iter()
            .flatten()
            .all(|floor| versions::satisfies(floor, &version)))
}

fn parse_digest(text: &str) -> Result<&str> {
    text.split_whitespace()
        .next()
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(|| InfraError::Download("Invalid SHA-256 digest".into()).into())
}

async fn download_with_checksum(url: &str, destination: &Path) -> Result<()> {
    let client = http::api_client()?;
    let checksum = http::send_validated(client.get(format!("{url}.sha256")), "Release checksum")
        .await?
        .text()
        .await
        .map_err(|e| InfraError::Download(e.to_string()))?;
    download_verified(url, destination, parse_digest(&checksum)?).await?;
    Ok(())
}

async fn install_rustup(home: &Path) -> Result<PathBuf> {
    let filename = format!("rustup-init{EXE_SUFFIX}");
    let url = format!(
        "https://static.rust-lang.org/rustup/dist/{}/{filename}",
        env!("FADOGEN_TARGET")
    );
    let temp = tempfile::tempdir()?;
    let installer = temp.path().join(filename);
    download_with_checksum(&url, &installer).await?;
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
    let path = env::var_os("PATH").unwrap_or_default();
    let rustup = match find_tool("rustup", &home, &path) {
        Some(rustup) => rustup,
        None if system_rust_fits(root, &home, &path, &SpawningCommands).await? => {
            return Ok(RustStatus::Ready);
        }
        None => install_rustup(&home).await?,
    };
    prepare_toolchain(root, &rustup, action, &SpawningCommands).await
}

mod manifest;

async fn prepare_toolchain(
    root: &Path,
    rustup: &Path,
    action: RustAction,
    runner: &impl CommandRunner,
) -> Result<RustStatus> {
    let run = async |args: &[&str]| {
        let mut cmd = silent_cmd(rustup);
        cmd.current_dir(root)
            .env("RUSTUP_AUTO_INSTALL", "1")
            .args(args);
        runner.run(cmd, "rustup", None).await
    };
    // Every rustup installs the toolchain of the project when asked which one
    // is active, but 1.28.0, and leaves an installed one at its release. The
    // unnamed `toolchain install` only exists since 1.28, and `--no-update`
    // since 1.29.
    let active = match run(&["show", "active-toolchain"]).await {
        Ok(active) => active,
        Err(_) => {
            run(&["toolchain", "install", "--no-self-update"]).await?;
            run(&["show", "active-toolchain"]).await?
        }
    };
    if let Some(minimum) = manifest::minimum(root).await?.as_deref() {
        let insufficient = async || -> Result<bool> {
            let compiler = run(&["which", "rustc"]).await?;
            let mut cmd = silent_cmd(compiler.trim());
            cmd.arg("--version");
            let version = runner.run(cmd, "rustc --version", None).await?;
            Ok(versions::required_update(minimum, &version).is_some())
        };
        if insufficient().await? {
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
            .ok("stable-x86_64-unknown-linux-gnu (default)")
            .ok("/tools/rustc\n")
            .ok("rustc 1.99.0 (abc)");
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
        assert_eq!(calls[0].args, ["show", "active-toolchain"]);
        assert_eq!(calls[0].env("RUSTUP_AUTO_INSTALL"), Some("1"));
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
        fs::write(workspace, "[workspace.package]\nrust-version='1.99'").unwrap();
        fs::write(
            package.join("Cargo.toml"),
            "[package]\nrust-version.workspace=true",
        )
        .unwrap();
        let runner = ScriptedCommands::new()
            .ok("1.95.0-x86_64-unknown-linux-gnu (default)")
            .ok("/tools/rustc")
            .ok("rustc 1.95.0");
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
        assert_eq!(calls[1].args, ["which", "rustc"]);
        assert!(
            !calls
                .iter()
                .any(|call| call.args.first().is_some_and(|arg| arg == "update"))
        );
    }

    /// rustup 1.26 to 1.28 refuse `--no-update` and those before 1.28 refuse
    /// `toolchain install` without a name, so neither may be asked of a
    /// rustup whose active toolchain answers.
    #[tokio::test]
    async fn an_older_rustup_is_asked_only_what_it_understands() {
        use crate::domain::projects::generation::scripted_commands::ScriptedCommands;
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("Cargo.toml"), "[package]").unwrap();
        let runner = ScriptedCommands::new().ok("stable-x86_64-unknown-linux-gnu (default)");
        let status = prepare_toolchain(
            dir.path(),
            Path::new("/usr/bin/rustup"),
            RustAction::Prepare,
            &runner,
        )
        .await
        .unwrap();
        assert_eq!(status, RustStatus::Ready);
        assert_eq!(runner.calls()[0].args, ["show", "active-toolchain"]);
    }

    #[tokio::test]
    async fn a_toolchain_rustup_does_not_install_by_itself_is_installed() {
        use crate::domain::projects::generation::scripted_commands::{
            ScriptedCommands, command_failed,
        };
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("Cargo.toml"), "[package]").unwrap();
        let runner = ScriptedCommands::new()
            .result(Err(command_failed("rustup", "toolchain is not installed")))
            .ok("")
            .ok("1.99.0-x86_64-unknown-linux-gnu (overridden)");
        let status = prepare_toolchain(
            dir.path(),
            Path::new("/tools/rustup"),
            RustAction::Prepare,
            &runner,
        )
        .await
        .unwrap();
        assert_eq!(status, RustStatus::Ready);
        let args: Vec<_> = runner.calls().into_iter().map(|call| call.args).collect();
        assert_eq!(args[1], ["toolchain", "install", "--no-self-update"]);
        assert_eq!(args[2], ["show", "active-toolchain"]);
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
        assert_eq!(find_tool("rustup", home.path(), &path), Some(candidate));
        let local = home.path().join("bin/rustup");
        fs::create_dir(home.path().join("bin")).unwrap();
        write_executable(&local, "#!/bin/sh\nexit 0", 0o755);
        assert_eq!(find_tool("rustup", home.path(), &path), Some(local));
    }

    /// Asks whether a system Rust answering `version` builds a project that
    /// holds `files` and declares `rust-version = "1.99"` unless they say
    /// otherwise.
    async fn fits(files: &[(&str, &str)], tools: &[&str], version: Result<String>) -> bool {
        use crate::domain::projects::generation::scripted_commands::ScriptedCommands;
        use crate::shared::test_exec::write_executable;
        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        let manifest = "[package]\nrust-version='1.99'";
        fs::write(root.join("Cargo.toml"), manifest).unwrap();
        for (name, text) in files {
            fs::write(root.join(name), text).unwrap();
        }
        let home = tempfile::tempdir().unwrap();
        let system = tempfile::tempdir().unwrap();
        for tool in tools {
            let program = system.path().join(format!("{tool}{EXE_SUFFIX}"));
            write_executable(&program, "#!/bin/sh\nexit 0", 0o755);
        }
        let runner = ScriptedCommands::new().result(version);
        let fits = system_rust_fits(root, home.path(), system.path().as_os_str(), &runner)
            .await
            .unwrap();
        for call in runner.calls() {
            // Windows completes the name with an extension of `PATHEXT`.
            let program = Path::new(&call.program).with_extension("");
            assert_eq!(program, system.path().join("rustc"));
            assert_eq!(call.current_dir.as_deref(), Some(root));
        }
        fits
    }

    const BOTH: &[&str] = &["cargo", "rustc"];

    fn homebrew() -> Result<String> {
        Ok("rustc 1.100.1 (20ddd0171 2026-11-25) (Homebrew)\n".into())
    }

    #[tokio::test]
    async fn a_recent_enough_system_rust_needs_no_rustup() {
        assert!(fits(&[], BOTH, homebrew()).await);
        for toolchain in [
            "[toolchain]\nchannel='stable'",
            "[toolchain]\nchannel='1.100.1'\ncomponents=['clippy']",
            "[toolchain]\nchannel='1.99'",
            "[toolchain]\nprofile='minimal'",
        ] {
            let files = [("rust-toolchain.toml", toolchain)];
            assert!(fits(&files, BOTH, homebrew()).await, "{toolchain}");
        }
        for toolchain in ["1.100\n", "stable\n"] {
            let files = [("rust-toolchain", toolchain)];
            assert!(fits(&files, BOTH, homebrew()).await, "{toolchain}");
        }
    }

    #[tokio::test]
    async fn the_edition_sets_a_floor_of_its_own() {
        for (edition, rustc, expected) in [
            ("edition='2024'", "1.84.1", false),
            ("edition='2024'", "1.85.0", true),
            ("edition='2021'", "1.84.1", true),
            ("edition='2021'", "1.55.0", false),
            ("edition='2099'", "1.100.1", false),
            ("edition.workspace=true", "1.84.1", false),
            ("", "1.84.1", true),
        ] {
            let manifest = format!("[package]\n{edition}\n[workspace.package]\nedition='2024'");
            let files = [("Cargo.toml", manifest.as_str())];
            let version = Ok(format!("rustc {rustc} (abc 2026-01-01)"));
            assert_eq!(fits(&files, BOTH, version).await, expected, "{edition}");
        }
    }

    #[tokio::test]
    async fn a_system_rust_that_cannot_build_the_project_leaves_it_to_rustup() {
        let old = || Ok("rustc 1.85.0 (4d91de4e4 2025-02-17)".into());
        assert!(!fits(&[], BOTH, old()).await);
        assert!(!fits(&[], BOTH, Ok("unexpected".into())).await);
        let silent = Err(ProjectError::InvalidInput("no version is set".into()));
        assert!(!fits(&[], BOTH, silent).await);
        assert!(!fits(&[], &["rustc"], homebrew()).await);
        assert!(!fits(&[], &["cargo"], homebrew()).await);
        for toolchain in [
            "[toolchain]\nchannel='1.101'",
            "[toolchain]\nchannel='nightly'",
            "[toolchain]\nchannel='nightly-2026-01-01'",
            "[toolchain]\npath='/opt/rust'",
            "[toolchain]\nchannel='stable'\ntargets=['wasm32-unknown-unknown']",
        ] {
            let files = [("rust-toolchain.toml", toolchain)];
            assert!(!fits(&files, BOTH, homebrew()).await, "{toolchain}");
        }
        let files = [("rust-toolchain", "nightly\n")];
        assert!(!fits(&files, BOTH, homebrew()).await);
    }

    #[tokio::test]
    #[ignore = "Hosted bench with isolated HOME, CARGO_HOME, RUSTUP_HOME and PATH"]
    async fn rust_bootstrap_builds_with_the_system_linker() {
        let home = cargo_home().unwrap();
        assert!(find_tool("rustup", &home, &std::env::var_os("PATH").unwrap()).is_none());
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
