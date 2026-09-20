//! Real write probe through the shared mount (ADR 0014).
//!
//! The libkrun write bug documented by #29 no longer reproduces, but the
//! probe keeps the door guarded on every switch to the Container mode: a
//! container writes a token file at the project's own path and the host
//! reads it back, exercising the exact virtiofs round trip the project pod
//! will depend on. Pointing the probe at the project path also covers, in
//! one gesture, a path Podman cannot mount (a `:` in it) and a path outside
//! the shared mounts of the Machine, where the write lands in a VM-local
//! directory the host never sees (review of PR #55).
//!
//! The container writes as the user the PHP member runs as on the channel,
//! so the verdict is the one the pod will live with: on a rootless Linux
//! host the image default, uid 33, cannot write where the member can. The
//! mount carries the member's relabel for the same reason: under SELinux an
//! unlabeled mount would refuse a project the pod reads.
//!
//! The container mounts the tree under the name the platform gives it where
//! the Engine runs, the one the member mounts it under. The channel cannot
//! tell that name, Windows sharing its channel with macOS: the caller hands
//! the probe the platform the pod specs are built for.

use std::path::Path;

use super::engine::{Platform, php_member_user, project_mount_relabel};
use super::machine;
use crate::domain::servers::provisioning::shell_quote;
use crate::domain::services::error::{Result, ServiceError};
use crate::domain::units::model::PinnedImage;
use crate::infra::podman::PodmanPort;

/// Prefix of the token file the probe writes at the project root. The full
/// name carries the invocation's unique token, so the probe can never
/// clobber a file the project happens to own. Written by the container,
/// read back and removed by the host.
pub const PROBE_FILE_PREFIX: &str = ".fadogen-write-probe-";

/// Probes that a container can really write through the shared mount at
/// `path`, using `image` (the project's own FrankenPHP image, already pinned
/// for its pod, so the probe pulls nothing the pod would not).
pub async fn probe_project_write(
    podman: &impl PodmanPort,
    platform: Platform,
    path: &Path,
    image: &PinnedImage,
) -> Result<()> {
    probe_with_token(podman, platform, path, image, &fresh_token()).await
}

/// A token no earlier probe run can have written, so a stale file left by a
/// crashed probe can never validate a write that did not happen. A
/// process-local sequence backs the clock: the grouped probe and its
/// per-project fallback draw tokens in quick succession, and a coarse
/// clock can hand out the same nanosecond twice.
fn fresh_token() -> String {
    static SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let sequence = SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("fadogen-write-probe-{nanos}-{sequence}")
}

/// Token-parametrized core of [`probe_project_write`], so tests can arrange
/// the host side of the round trip.
async fn probe_with_token(
    podman: &impl PodmanPort,
    platform: Platform,
    path: &Path,
    image: &PinnedImage,
    token: &str,
) -> Result<()> {
    // The whole word list is re-split by the remote shell, so every
    // path-bearing word is single-quoted. A `:` in the path survives the
    // quoting but makes the --volume flag malformed, which podman itself
    // refuses: exactly the failure the probe exists to surface. tee as the
    // entrypoint takes the token on standard input, so no shell runs inside
    // the container and nothing needs nested quoting. The mount carries the
    // relabel the PHP member mounts the project with on this channel, read
    // from the source the member Unit reads.
    let options = project_mount_relabel(podman.channel())
        .map(|relabel| format!(":{relabel}"))
        .unwrap_or_default();
    // The tree is mounted under the name the platform gives it where the
    // Engine runs, on both sides of the volume, read from the source the
    // member Unit reads. The host reads the file back by its own path.
    let machine_path = platform.machine_path(path)?;
    let volume = shell_quote(&format!("{machine_path}:{machine_path}{options}"));
    let file_name = format!("{PROBE_FILE_PREFIX}{token}");
    let target = shell_quote(&format!("{machine_path}/{file_name}"));
    let reference = image.reference();
    // The probe writes as the user the PHP member runs as on this channel,
    // read from the source the member Unit reads: under any other user it
    // would judge a write the pod never performs.
    let user = php_member_user(podman.channel()).map(|user| user.to_string());
    let mut command = vec!["podman", "run", "--rm", "-i"];
    if let Some(user) = &user {
        command.extend(["--user", user]);
    }
    command.extend([
        "--volume",
        &volume,
        "--entrypoint",
        "tee",
        &reference,
        &target,
    ]);
    let host_file = path.join(&file_name);
    match podman.ssh(&command, Some(token.as_bytes())).await {
        Ok(output) if output.success() => {}
        Ok(output) => {
            // A partial write may have landed before the failure.
            let _ = std::fs::remove_file(&host_file);
            return Err(probe_failed(path, output.stderr.trim()));
        }
        Err(e) => {
            // The transport can fail after the remote tee wrote the token.
            let _ = std::fs::remove_file(&host_file);
            return Err(machine::unavailable(e));
        }
    }

    // The host-side read is the round trip: a write that only landed in a
    // VM-local directory (project path outside the shared mounts) is
    // invisible here. The token file is removed either way.
    let read_back = std::fs::read_to_string(&host_file);
    let _ = std::fs::remove_file(&host_file);
    match read_back {
        Ok(content) if content == token => Ok(()),
        Ok(_) => Err(probe_failed(
            path,
            "the file read back on the host does not carry the token the container wrote",
        )),
        // Only a missing file proves the write stayed VM-local; any other
        // host I/O error (permissions, unreadable mount) is its own story
        // and blaming the shared mounts would send the user chasing the
        // wrong cause.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(probe_failed(
            path,
            "the container's write never reached the host: the project path is outside the shared mounts of the Machine",
        )),
        Err(e) => Err(probe_failed(
            path,
            format!("the host could not read the probe file back: {e}"),
        )),
    }
}

/// The probe verdict when the write did not survive the round trip.
fn probe_failed(path: &Path, detail: impl Into<String>) -> ServiceError {
    ServiceError::WriteProbeFailed {
        path: path.display().to_string(),
        detail: detail.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infra::podman::fake::{PodmanCall, ScriptedPodman, command_failed};
    use crate::infra::podman::{Channel, CommandOutput};

    const TOKEN: &str = "fadogen-write-probe-42";

    fn image() -> PinnedImage {
        PinnedImage::new("docker.io/serversideup/php", "8.4.23-frankenphp-v4.5.1")
    }

    fn ok_output() -> CommandOutput {
        CommandOutput {
            code: Some(0),
            stdout: TOKEN.into(),
            stderr: String::new(),
        }
    }

    #[tokio::test]
    async fn probe_writes_from_a_container_and_reads_back_on_the_host() {
        let dir = tempfile::tempdir().unwrap();
        // Simulate the shared mount: the container's write (scripted OK)
        // landed the token file at the project path on the host.
        std::fs::write(
            dir.path().join(format!("{PROBE_FILE_PREFIX}{TOKEN}")),
            TOKEN,
        )
        .unwrap();
        let podman = ScriptedPodman::new().ssh_output(ok_output());

        probe_with_token(&podman, Platform::MACOS_ARM64, dir.path(), &image(), TOKEN)
            .await
            .expect("probe succeeds");

        // The write travels through `podman run` inside the Machine: the
        // project tree mounted at its own path, tee as entrypoint (the token
        // arrives on stdin, no nested shell quoting), the image the pod
        // itself uses. Path-bearing words are single-quoted for the remote
        // shell re-split.
        let path = dir.path().display();
        assert_eq!(
            podman.calls(),
            vec![PodmanCall::Ssh {
                command: [
                    "podman",
                    "run",
                    "--rm",
                    "-i",
                    "--volume",
                    &format!("'{path}:{path}'"),
                    "--entrypoint",
                    "tee",
                    "docker.io/serversideup/php:8.4.23-frankenphp-v4.5.1",
                    &format!("'{path}/{PROBE_FILE_PREFIX}{TOKEN}'"),
                ]
                .iter()
                .map(ToString::to_string)
                .collect(),
                stdin: Some(TOKEN.as_bytes().to_vec()),
            }]
        );
        // The probe cleans its token file up.
        assert!(
            !dir.path()
                .join(format!("{PROBE_FILE_PREFIX}{TOKEN}"))
                .exists()
        );
    }

    /// The `--user` value of the recorded probe command, `None` when the
    /// command leaves the image default.
    fn probe_user(podman: &ScriptedPodman) -> Option<String> {
        let calls = podman.calls();
        let [PodmanCall::Ssh { command, .. }] = calls.as_slice() else {
            panic!("one probe command expected, got {calls:?}");
        };
        command
            .iter()
            .position(|word| word == "--user")
            .map(|at| command[at + 1].clone())
    }

    #[tokio::test]
    async fn the_probe_writes_as_the_user_the_php_member_runs_as() {
        // A probe in uid 33 on a rootless Linux host would refuse a project
        // the pod serves: the member runs as root of the container there,
        // and the probe has to write as the same user (ADR 0014).
        for podman in [ScriptedPodman::on(Channel::Local), ScriptedPodman::new()] {
            let member = php_member_user(podman.channel()).map(|user| user.to_string());
            let dir = tempfile::tempdir().unwrap();
            let podman = podman.ssh_output(ok_output());

            // The host side of the round trip is not arranged: only the
            // recorded command matters here.
            let _ =
                probe_with_token(&podman, Platform::MACOS_ARM64, dir.path(), &image(), TOKEN).await;

            assert_eq!(probe_user(&podman), member, "{:?}", podman.channel());
        }
    }

    /// The `--volume` value of the recorded probe command.
    fn probe_volume(podman: &ScriptedPodman) -> String {
        let calls = podman.calls();
        let [PodmanCall::Ssh { command, .. }] = calls.as_slice() else {
            panic!("one probe command expected, got {calls:?}");
        };
        let at = command
            .iter()
            .position(|word| word == "--volume")
            .expect("the probe mounts the project");
        command[at + 1].clone()
    }

    #[tokio::test]
    async fn the_probe_relabels_the_project_mount_on_the_local_channel_alone() {
        // Under SELinux an unlabeled home directory is unreadable from a
        // container, so the probe mounts the project as the member does,
        // with the shared relabel. The Machine mounts through virtiofs, which
        // takes no label (ADR 0014). The option stays inside the quoted word.
        for (podman, options) in [
            (ScriptedPodman::on(Channel::Local), ":z"),
            (ScriptedPodman::new(), ""),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let podman = podman.ssh_output(ok_output());

            let _ =
                probe_with_token(&podman, Platform::MACOS_ARM64, dir.path(), &image(), TOKEN).await;

            let path = dir.path().display();
            assert_eq!(
                probe_volume(&podman),
                format!("'{path}:{path}{options}'"),
                "{:?}",
                podman.channel()
            );
        }
    }

    #[tokio::test]
    async fn a_failing_container_write_refuses_the_probe() {
        // Covers the libkrun write bug and a path Podman cannot mount (a
        // `:` in it makes the --volume flag malformed): podman exits
        // non-zero and its stderr travels into the error.
        let dir = tempfile::tempdir().unwrap();
        let podman = ScriptedPodman::new().ssh_output(CommandOutput {
            code: Some(126),
            stdout: String::new(),
            stderr: "Error: invalid volume".into(),
        });

        let err = probe_with_token(&podman, Platform::MACOS_ARM64, dir.path(), &image(), TOKEN)
            .await
            .expect_err("failing write surfaces");

        assert!(matches!(
            err,
            ServiceError::WriteProbeFailed { path, detail }
                if path == dir.path().display().to_string()
                    && detail.contains("invalid volume")
        ));
    }

    #[tokio::test]
    async fn a_write_that_never_reaches_the_host_refuses_the_probe() {
        // A project path outside the shared mounts of the Machine: podman
        // creates an empty VM-local directory, the container writes happily,
        // and the host never sees the file.
        let dir = tempfile::tempdir().unwrap();
        let podman = ScriptedPodman::new().ssh_output(ok_output());

        let err = probe_with_token(&podman, Platform::MACOS_ARM64, dir.path(), &image(), TOKEN)
            .await
            .expect_err("host-side read fails");

        assert!(matches!(
            err,
            ServiceError::WriteProbeFailed { detail, .. }
                if detail.contains("outside the shared mounts")
        ));
    }

    #[tokio::test]
    async fn a_stale_token_file_cannot_validate_the_probe() {
        // A crashed earlier probe left its file behind; the fresh run's
        // token differs, so the stale content proves nothing.
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(format!("{PROBE_FILE_PREFIX}{TOKEN}")),
            "fadogen-write-probe-1",
        )
        .unwrap();
        let podman = ScriptedPodman::new().ssh_output(ok_output());

        let err = probe_with_token(&podman, Platform::MACOS_ARM64, dir.path(), &image(), TOKEN)
            .await
            .expect_err("stale token surfaces");

        assert!(matches!(err, ServiceError::WriteProbeFailed { .. }));
        // The stale file is cleaned up all the same.
        assert!(
            !dir.path()
                .join(format!("{PROBE_FILE_PREFIX}{TOKEN}"))
                .exists()
        );
    }

    #[tokio::test]
    async fn a_broken_boundary_surfaces_as_machine_unavailable() {
        let dir = tempfile::tempdir().unwrap();
        let podman =
            ScriptedPodman::new().ssh_result(Err(command_failed("machine ssh", "not running")));

        let err = probe_with_token(&podman, Platform::MACOS_ARM64, dir.path(), &image(), TOKEN)
            .await
            .expect_err("boundary failure surfaces");

        assert!(matches!(err, ServiceError::MachineUnavailable(d) if d.contains("not running")));
    }

    #[test]
    fn fresh_tokens_never_repeat() {
        assert_ne!(fresh_token(), fresh_token());
    }
}
