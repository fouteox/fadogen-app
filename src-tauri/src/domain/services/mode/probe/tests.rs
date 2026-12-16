use super::*;
#[cfg(unix)]
use crate::infra::podman::Channel;
use crate::infra::podman::CommandOutput;
#[cfg(unix)]
use crate::infra::podman::fake::{PodmanCall, replay_podman};
use crate::infra::podman::fake::{ScriptedPodman, command_failed};

const TOKEN: &str = "fadogen-write-probe-42";

fn image() -> PinnedImage {
    PinnedImage::new("docker.io/serversideup/php", "8.4.28-frankenphp-v5.2.4")
}

fn ok_output() -> CommandOutput {
    CommandOutput {
        code: Some(0),
        stdout: TOKEN.into(),
        stderr: String::new(),
    }
}

#[cfg(unix)]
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
    // itself uses. Every value is a variable of the script, read back
    // here by a real shell.
    let path = dir.path().display();
    let calls = podman.calls();
    let [call @ PodmanCall::Ssh { command, .. }] = calls.as_slice() else {
        panic!("one probe command expected, got {calls:?}");
    };
    assert_eq!(command, &["sh"]);
    let replayed = replay_podman(&call.script().unwrap());
    assert_eq!(
        replayed.args,
        [
            "run",
            "--rm",
            "-i",
            "--volume",
            &format!("{path}:{path}"),
            "--entrypoint",
            "tee",
            "docker.io/serversideup/php:8.4.28-frankenphp-v5.2.4",
            &format!("{path}/{PROBE_FILE_PREFIX}{TOKEN}"),
        ]
    );
    assert_eq!(replayed.stdin, TOKEN.as_bytes());
    // The probe cleans its token file up.
    assert!(
        !dir.path()
            .join(format!("{PROBE_FILE_PREFIX}{TOKEN}"))
            .exists()
    );
}

#[cfg(unix)]
/// The `--user` value of the recorded probe command, `None` when the
/// command leaves the image default.
fn probe_user(podman: &ScriptedPodman) -> Option<String> {
    let command = probe_command(podman);
    command
        .iter()
        .position(|word| word == "--user")
        .map(|at| command[at + 1].clone())
}

#[cfg(unix)]
/// The arguments the recorded probe script hands `podman`, read back by
/// a real shell.
fn probe_command(podman: &ScriptedPodman) -> Vec<String> {
    let calls = podman.calls();
    let [call] = calls.as_slice() else {
        panic!("one probe command expected, got {calls:?}");
    };
    replay_podman(&call.script().expect("the probe is a script")).args
}

#[cfg(unix)]
#[tokio::test]
async fn the_probe_writes_as_the_user_the_php_member_runs_as() {
    // A probe in uid 33 on a rootless Linux host would refuse a project
    // the pod serves: the member runs as root of the container there,
    // and the probe has to write as the same user (ADR 0014).
    for (podman, expected) in [
        (ScriptedPodman::on(Channel::Local), Some("0:0")),
        (ScriptedPodman::new(), None),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let podman = podman.ssh_output(ok_output());

        // The host side of the round trip is not arranged: only the
        // recorded command matters here.
        let _ = probe_with_token(&podman, Platform::MACOS_ARM64, dir.path(), &image(), TOKEN).await;

        assert_eq!(
            probe_user(&podman).as_deref(),
            expected,
            "{:?}",
            podman.channel()
        );
    }
}

#[cfg(unix)]
/// The `--volume` value of the recorded probe command.
fn probe_volume(podman: &ScriptedPodman) -> String {
    let command = probe_command(podman);
    let at = command
        .iter()
        .position(|word| word == "--volume")
        .expect("the probe mounts the project");
    command[at + 1].clone()
}

#[cfg(unix)]
#[tokio::test]
async fn the_probe_relabels_the_project_mount_on_the_local_channel_alone() {
    // Under SELinux an unlabeled home directory is unreadable from a
    // container, so the probe mounts the project as the member does,
    // with the shared relabel. The Machine mounts through virtiofs, which
    // takes no label (ADR 0014). The option stays inside the volume value.
    for (podman, options) in [
        (ScriptedPodman::on(Channel::Local), ":z"),
        (ScriptedPodman::new(), ""),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let podman = podman.ssh_output(ok_output());

        let _ = probe_with_token(&podman, Platform::MACOS_ARM64, dir.path(), &image(), TOKEN).await;

        let path = dir.path().display();
        assert_eq!(
            probe_volume(&podman),
            format!("{path}:{path}{options}"),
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
fn probe_filenames_use_a_compact_v4_uuid() {
    // The probe filename already supplies the prefix. A UUID avoids
    // relying on the clock or a sequence that resets on every launch.
    let token = fresh_token();
    let id = uuid::Uuid::parse_str(&token).expect("a single UUID as the filename suffix");
    assert_eq!(id.get_version(), Some(uuid::Version::Random));
    assert_eq!(token, id.simple().to_string());
}
