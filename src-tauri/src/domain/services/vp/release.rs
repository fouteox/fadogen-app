//! The vp release binaries.fadogen.app publishes, and its installation.
//!
//! The archive holds the binary vite-plus publishes on npm for this
//! platform, checked there against npm's SHA-512 and here against the
//! SHA-256 of the catalogue, with the lockfile its first start installs
//! the vite-plus package from. The app hands over to that binary exactly as
//! the official installers do: it deploys itself into its own home, sets up
//! its shims and the user's shell profiles, and a newer binary set up over
//! an older install upgrades it.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use log::info;
use serde::Deserialize;

use super::model::VpUpdate;
use crate::domain::services::error::{Result, ServiceError};
use crate::infra::archive::{archive_extension_from_filename, extract_archive};
use crate::infra::command::silent_cmd;
use crate::infra::{
    BINARIES_BASE_URL, DOWNLOAD_TIMEOUT, EmittingInstallParams, binary_download_url, fetch_json,
    install_with_events, paths,
};
use crate::shared::event_emitter::EventEmitter;

/// Service id of the download events.
const SERVICE_ID: &str = "vp";

/// The binary at the root of the archive.
#[cfg(windows)]
const BINARY: &str = "vp.exe";
#[cfg(not(windows))]
const BINARY: &str = "vp";

/// The shell whose syntax the binary prints its directories in once set up.
#[cfg(windows)]
const SETUP_SHELL: &str = "powershell";
#[cfg(not(windows))]
const SETUP_SHELL: &str = "sh";

/// What a binary that sets itself up answers the installers' probe.
const SELF_SETUP_SUPPORT: &str = "vite-plus-self-setup-v1";

/// The catalogue record of the vp release for this platform.
#[derive(Debug, Clone, Deserialize)]
pub struct VpRelease {
    pub latest: String,
    pub sha256: String,
    pub filename: String,
}

/// Reads the vp release binaries.fadogen.app publishes for this platform.
pub async fn fetch_release() -> Result<VpRelease> {
    let url = format!(
        "{BINARIES_BASE_URL}/metadata-vp-{}-{}.json",
        paths::platform_name(),
        paths::arch_name()
    );
    Ok(fetch_json(&url, DOWNLOAD_TIMEOUT).await?)
}

/// Downloads `release`, checks its SHA-256, and hands over to its binary,
/// which installs vp, or upgrades the vp already installed.
pub async fn install(emitter: &EventEmitter, release: &VpRelease) -> Result<()> {
    // Under the directory the app runs its own binaries from: a temporary
    // directory can sit on a mount that forbids execution.
    let base = paths::bin_dir()?;
    std::fs::create_dir_all(&base)?;
    let work = private_directory(&base)?;
    let archive = work.path().join(format!(
        "{SERVICE_ID}.{}",
        archive_extension_from_filename(&release.filename)
    ));
    let destination = work.path().to_path_buf();
    install_with_events(
        &EmittingInstallParams {
            emitter,
            service_id: SERVICE_ID,
            url: &binary_download_url(&release.filename),
            temp_archive: &archive,
            version_label: Some(&release.latest),
            sha256: Some(&release.sha256),
            timeout: DOWNLOAD_TIMEOUT,
        },
        || {},
        move |archive| unpack(archive, &destination).map(|_| ()),
    )
    .await?;
    let binary = work.path().join(SERVICE_ID).join(BINARY);
    tokio::task::spawn_blocking(move || hand_over(&binary))
        .await
        .map_err(|e| ServiceError::Shell(format!("Task join error: {e}")))??;
    info!("[vp] Set up vite-plus {}", release.latest);
    Ok(())
}

/// A new directory under `base` only the user can reach, removed with the
/// value: the binary runs from it before it has deployed itself.
fn private_directory(base: &Path) -> std::io::Result<tempfile::TempDir> {
    let mut builder = tempfile::Builder::new();
    builder.prefix("fadogen-vp-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    builder.tempdir_in(base)
}

/// Unpacks the archive into `directory/vp`, where its files sit side by
/// side: the binary reads its lockfile, and on Windows its trampoline,
/// beside itself.
fn unpack(archive: &Path, directory: &Path) -> crate::infra::error::Result<PathBuf> {
    extract_archive(archive, directory, SERVICE_ID, false)
}

/// Runs the hand-over of the official installers on `binary`: the probe
/// that tells a binary able to set itself up, then the setup itself, non
/// interactive, which prints the directories it chose on its standard
/// output and its progress on its standard error.
fn hand_over(binary: &Path) -> Result<()> {
    let probe = silent_cmd(binary)
        .arg("--help")
        .env("VP_SELF_SETUP_SUPPORT_CHECK", "1")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| ServiceError::Shell(format!("Failed to run vp: {e}")))?;
    if !probe.status.success()
        || String::from_utf8_lossy(&probe.stdout).trim() != SELF_SETUP_SUPPORT
    {
        return Err(ServiceError::Shell(
            "the vp of binaries.fadogen.app does not set itself up as its installers expect".into(),
        ));
    }
    let setup = setup_command(binary)
        .output()
        .map_err(|e| ServiceError::Shell(format!("Failed to run vp: {e}")))?;
    let progress = String::from_utf8_lossy(&setup.stderr);
    for line in progress.lines().filter(|line| !line.trim().is_empty()) {
        info!("[vp] {line}");
    }
    if !setup.status.success() {
        return Err(ServiceError::Shell(format!(
            "vp setup failed (exit {}): {}",
            setup.status.code().unwrap_or(-1),
            progress.trim()
        )));
    }
    Ok(())
}

/// The setup run: `CI` keeps it from asking anything, and lets it manage
/// Node.js where no other Node.js is set up.
fn setup_command(binary: &Path) -> std::process::Command {
    let mut command = silent_cmd(binary);
    command
        .env("VP_SELF_SETUP_SHELL", SETUP_SHELL)
        .env("CI", "1")
        .stdin(Stdio::null());
    command
}

/// The update `release` offers over the `installed` version: one only when
/// it is newer, so a vp the user upgraded past the catalogue is left alone.
pub fn update_over(installed: &str, release: &VpRelease) -> VpUpdate {
    let newer = matches!(
        (release_key(&release.latest), release_key(installed)),
        (Some(latest), Some(installed)) if latest > installed
    );
    VpUpdate {
        latest_version: newer.then(|| release.latest.clone()),
        update_available: newer,
    }
}

/// `X.Y.Z` as numbers, then whether it is a release: a pre-release orders
/// before the release of the same numbers, and build metadata is ignored.
fn release_key(version: &str) -> Option<(u64, u64, u64, bool)> {
    let version = version.split('+').next()?;
    let (core, pre_release) = match version.split_once('-') {
        Some((core, _)) => (core, true),
        None => (version, false),
    };
    let mut parts = core.split('.').map(|part| part.parse::<u64>().ok());
    let key = (parts.next()??, parts.next()??, parts.next()??, !pre_release);
    parts.next().is_none().then_some(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(latest: &str) -> VpRelease {
        VpRelease {
            latest: latest.into(),
            sha256: "a".repeat(64),
            filename: format!("vp-{latest}-{}-linux-x86_64.tar.gz", "a".repeat(64)),
        }
    }

    #[test]
    fn the_catalogue_record_reads_as_published() {
        let record: VpRelease = serde_json::from_str(
            r#"{"latest": "1.9.0", "sha256": "ab", "filename": "vp-1.9.0-ab-darwin-arm64.tar.gz", "deps": "cd"}"#,
        )
        .unwrap();
        assert_eq!(
            (
                record.latest.as_str(),
                record.sha256.as_str(),
                record.filename.as_str()
            ),
            ("1.9.0", "ab", "vp-1.9.0-ab-darwin-arm64.tar.gz")
        );
    }

    #[test]
    fn only_a_newer_release_is_an_update() {
        let update = update_over("1.8.0", &release("1.9.0"));
        assert!(update.update_available);
        assert_eq!(update.latest_version.as_deref(), Some("1.9.0"));
        for installed in ["1.9.0", "1.10.0", "2.0.0"] {
            let update = update_over(installed, &release("1.9.0"));
            assert!(!update.update_available, "{installed}");
            assert_eq!(update.latest_version, None);
        }
        // 1.10 orders after 1.9, not as text.
        assert!(update_over("1.9.0", &release("1.10.0")).update_available);
        assert!(update_over("1.9.0-alpha.1", &release("1.10.0")).update_available);
        // A pre-release orders before its release, and build metadata counts for nothing.
        assert!(update_over("1.9.0-rc.1", &release("1.9.0")).update_available);
        assert!(!update_over("1.9.0+build.7", &release("1.9.0")).update_available);
        assert!(!update_over("1.10.0-rc.1", &release("1.9.0")).update_available);
        assert!(!update_over("unknown", &release("1.10.0")).update_available);
        assert!(!update_over("1.9.0", &release("1.10")).update_available);
    }

    #[test]
    fn the_setup_never_waits_on_a_question() {
        let command = setup_command(Path::new("/tmp/vp"));
        let envs: Vec<_> = command.get_envs().collect();
        assert!(envs.contains(&(
            std::ffi::OsStr::new("VP_SELF_SETUP_SHELL"),
            Some(std::ffi::OsStr::new(SETUP_SHELL))
        )));
        assert!(envs.contains(&(std::ffi::OsStr::new("CI"), Some(std::ffi::OsStr::new("1")))));
    }

    #[cfg(unix)]
    #[test]
    fn the_work_directory_is_private_and_goes_with_its_value() {
        use std::os::unix::fs::PermissionsExt;
        let base = tempfile::tempdir().unwrap();
        let first = private_directory(base.path()).unwrap();
        let second = private_directory(base.path()).unwrap();
        assert_ne!(first.path(), second.path());
        let mode = std::fs::metadata(first.path())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700);
        let path = first.path().to_path_buf();
        drop(first);
        assert!(!path.exists());
    }

    /// The archive binaries.fadogen.app publishes, its files at the root:
    /// a fake `vp` that answers the probe, then records the setup it runs,
    /// with the lockfile and the license beside it.
    #[cfg(unix)]
    fn published_archive(directory: &Path, vp: &str) -> PathBuf {
        use flate2::{Compression, write::GzEncoder};
        let archive = directory.join("vp.tar.gz");
        let mut builder = tar::Builder::new(GzEncoder::new(
            std::fs::File::create(&archive).unwrap(),
            Compression::default(),
        ));
        for (name, content, mode) in [
            ("./vp", vp, 0o755),
            ("./vp-install-lock.yaml", "lockfileVersion: '9.0'\n", 0o644),
            ("./LICENSE", "MIT License\n", 0o644),
        ] {
            let mut header = tar::Header::new_gnu();
            header.set_size(content.len() as u64);
            header.set_mode(mode);
            header.set_cksum();
            builder
                .append_data(&mut header, name, content.as_bytes())
                .unwrap();
        }
        builder.into_inner().unwrap().finish().unwrap();
        archive
    }

    // A shell script stands for the binary, which only a unix host can run as one.
    #[cfg(unix)]
    const FAKE_VP: &str = r#"#!/bin/sh
dir=$(dirname "$0")
if [ "$VP_SELF_SETUP_SUPPORT_CHECK" = 1 ]; then echo vite-plus-self-setup-v1; exit 0; fi
[ -f "$dir/vp-install-lock.yaml" ] || { echo "no lockfile beside the binary" >&2; exit 3; }
printf '%s %s %s\n' "$VP_SELF_SETUP_SHELL" "$CI" "$#" > "$dir/../setup"
echo "info: installing vite-plus" >&2
echo 'INSTALL_DIR="/home/dev/.vite-plus"'
"#;

    #[cfg(unix)]
    #[test]
    fn the_published_binary_sets_itself_up_beside_its_lockfile() {
        let work = tempfile::tempdir().unwrap();
        let archive = published_archive(work.path(), FAKE_VP);

        let unpacked = unpack(&archive, work.path()).unwrap();
        hand_over(&unpacked.join(BINARY)).unwrap();

        assert_eq!(
            std::fs::read_to_string(work.path().join("setup")).unwrap(),
            "sh 1 0\n"
        );
        assert!(unpacked.join("LICENSE").is_file());
    }

    #[cfg(unix)]
    #[test]
    fn a_binary_that_does_not_set_itself_up_is_refused_before_it_runs() {
        let work = tempfile::tempdir().unwrap();
        let archive = published_archive(
            work.path(),
            "#!/bin/sh\necho \"[$VP_SELF_SETUP_SHELL]\" >> \"$(dirname \"$0\")/../runs\"\necho legacy\n",
        );
        let unpacked = unpack(&archive, work.path()).unwrap();

        let error = hand_over(&unpacked.join(BINARY)).unwrap_err();

        assert!(
            error.to_string().contains("does not set itself up"),
            "{error}"
        );
        // The probe ran, as with the installers, and the setup never did.
        assert_eq!(
            std::fs::read_to_string(work.path().join("runs")).unwrap(),
            "[]\n"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_setup_reports_what_the_binary_said() {
        let work = tempfile::tempdir().unwrap();
        let archive = published_archive(
            work.path(),
            "#!/bin/sh\n[ \"$VP_SELF_SETUP_SUPPORT_CHECK\" = 1 ] && { echo vite-plus-self-setup-v1; exit 0; }\necho 'error: registry unreachable' >&2\nexit 2\n",
        );
        let unpacked = unpack(&archive, work.path()).unwrap();

        let error = hand_over(&unpacked.join(BINARY)).unwrap_err().to_string();

        assert!(error.contains("exit 2"), "{error}");
        assert!(error.contains("registry unreachable"), "{error}");
    }
}
