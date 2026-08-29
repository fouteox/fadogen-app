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

use std::path::Path;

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
    path: &Path,
    image: &PinnedImage,
) -> Result<()> {
    probe_with_token(podman, path, image, &fresh_token()).await
}

/// Upper bound of probe targets per `podman run`: each target adds a
/// `--volume` flag and a file argument to the LOCAL podman argv, and an
/// unbounded list could hit the platform's process argument limit before
/// any probe runs (Codex review of PR #66). 64 targets keep the argv in
/// the tens of kilobytes while one run still covers every realistic
/// installation.
const PROBE_RUN_LIMIT: usize = 64;

/// Probes every project of `targets` in a bounded number of `podman run`s
/// (issue #58): the targets are grouped by pinned image — a write that
/// succeeds under one image proves nothing about another whose default
/// user or permissions differ, so each project is probed under ITS OWN
/// image exactly like the sequential path did (Codex review of PR #66) —
/// and each group runs at most [`PROBE_RUN_LIMIT`] targets per command.
/// The run count is bounded by the distinct image count, not by N.
///
/// Within one run the container mounts every target path and `tee` writes
/// the shared token through each mount, then the host reads each file back
/// — the same round trip as [`probe_project_write`], paid once per group
/// instead of once per project.
///
/// A failed run does not say WHICH volume was refused: each project of the
/// run is then re-probed alone, so the fault is attributed to its project
/// exactly like the sequential path did — and when every single probe
/// passes, the capability the probe guards is proven per project and the
/// unattributable grouped failure does not refuse the switch. A failed
/// host read-back already names its project and surfaces directly.
pub async fn probe_project_writes(
    podman: &impl PodmanPort,
    targets: &[(&Path, &PinnedImage)],
) -> Result<()> {
    probe_grouped_with_token(podman, targets, PROBE_RUN_LIMIT, &fresh_token()).await
}

/// Grouping core of [`probe_project_writes`], token- and limit-
/// parametrized so tests can arrange the host side and exercise the
/// chunking without 64 targets. Groups keep the callers' target order.
async fn probe_grouped_with_token(
    podman: &impl PodmanPort,
    targets: &[(&Path, &PinnedImage)],
    run_limit: usize,
    token: &str,
) -> Result<()> {
    let mut groups: Vec<(String, Vec<(&Path, &PinnedImage)>)> = Vec::new();
    for &(path, image) in targets {
        let reference = image.reference();
        match groups.iter_mut().find(|(known, _)| *known == reference) {
            Some((_, group)) => group.push((path, image)),
            None => groups.push((reference, vec![(path, image)])),
        }
    }
    for (_, group) in groups {
        for chunk in group.chunks(run_limit) {
            match chunk {
                [] => {}
                [(path, image)] => probe_with_token(podman, path, image, token).await?,
                _ => probe_batch_with_token(podman, chunk, token).await?,
            }
        }
    }
    Ok(())
}

/// Token-parametrized single-run core: every target of `targets` shares
/// one image (the grouping above guarantees it).
async fn probe_batch_with_token(
    podman: &impl PodmanPort,
    targets: &[(&Path, &PinnedImage)],
    token: &str,
) -> Result<()> {
    let file_name = format!("{PROBE_FILE_PREFIX}{token}");
    let volumes: Vec<String> = targets
        .iter()
        .map(|(path, _)| shell_quote(&format!("{0}:{0}", path.display())))
        .collect();
    let files: Vec<String> = targets
        .iter()
        .map(|(path, _)| shell_quote(&format!("{}/{file_name}", path.display())))
        .collect();
    let reference = targets[0].1.reference();
    let mut command = vec!["podman", "run", "--rm", "-i"];
    for volume in &volumes {
        command.push("--volume");
        command.push(volume);
    }
    command.extend(["--entrypoint", "tee", &reference]);
    command.extend(files.iter().map(String::as_str));
    let host_files: Vec<std::path::PathBuf> = targets
        .iter()
        .map(|(path, _)| path.join(&file_name))
        .collect();
    let cleanup = || {
        for host_file in &host_files {
            let _ = std::fs::remove_file(host_file);
        }
    };
    match podman.ssh(&command, Some(token.as_bytes())).await {
        Ok(output) if output.success() => {}
        Ok(output) => {
            // Partial writes may have landed before the failure.
            cleanup();
            log::warn!(
                "[Mode] Grouped write probe failed, re-probing each project alone: {}",
                output.stderr.trim()
            );
            for (path, image) in targets {
                probe_project_write(podman, path, image).await?;
            }
            return Ok(());
        }
        Err(e) => {
            // The transport can fail after the remote tee wrote the tokens
            // — and re-probing over a broken boundary attributes nothing.
            cleanup();
            return Err(machine::unavailable(e));
        }
    }

    for ((path, _), host_file) in targets.iter().zip(&host_files) {
        let read_back = std::fs::read_to_string(host_file);
        let _ = std::fs::remove_file(host_file);
        match read_back {
            Ok(content) if content == token => {}
            Ok(_) => {
                cleanup();
                return Err(probe_failed(
                    path,
                    "the file read back on the host does not carry the token the container wrote",
                ));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                cleanup();
                return Err(probe_failed(
                    path,
                    "the container's write never reached the host: the project path is outside the shared mounts of the Machine",
                ));
            }
            Err(e) => {
                cleanup();
                return Err(probe_failed(
                    path,
                    format!("the host could not read the probe file back: {e}"),
                ));
            }
        }
    }
    Ok(())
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
    path: &Path,
    image: &PinnedImage,
    token: &str,
) -> Result<()> {
    // The whole word list is re-split by the remote shell, so every
    // path-bearing word is single-quoted. A `:` in the path survives the
    // quoting but makes the --volume flag malformed, which podman itself
    // refuses: exactly the failure the probe exists to surface. tee as the
    // entrypoint takes the token on standard input, so no shell runs inside
    // the container and nothing needs nested quoting.
    let volume = shell_quote(&format!("{0}:{0}", path.display()));
    let file_name = format!("{PROBE_FILE_PREFIX}{token}");
    let target = shell_quote(&format!("{}/{file_name}", path.display()));
    let reference = image.reference();
    let command = [
        "podman",
        "run",
        "--rm",
        "-i",
        "--volume",
        &volume,
        "--entrypoint",
        "tee",
        &reference,
        &target,
    ];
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
    use crate::infra::podman::CommandOutput;
    use crate::infra::podman::fake::{PodmanCall, ScriptedPodman, command_failed};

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

        probe_with_token(&podman, dir.path(), &image(), TOKEN)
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

        let err = probe_with_token(&podman, dir.path(), &image(), TOKEN)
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

        let err = probe_with_token(&podman, dir.path(), &image(), TOKEN)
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

        let err = probe_with_token(&podman, dir.path(), &image(), TOKEN)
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

        let err = probe_with_token(&podman, dir.path(), &image(), TOKEN)
            .await
            .expect_err("boundary failure surfaces");

        assert!(matches!(err, ServiceError::MachineUnavailable(d) if d.contains("not running")));
    }

    #[test]
    fn fresh_tokens_never_repeat() {
        assert_ne!(fresh_token(), fresh_token());
    }

    #[tokio::test]
    async fn a_grouped_probe_writes_every_project_in_one_run() {
        // N projects used to cost N `podman run` round trips: one run
        // mounts every project path and `tee` writes the shared token
        // through each mount (issue #58). The host still reads each file
        // back, so the per-project round trip stays fully exercised.
        let alpha = tempfile::tempdir().unwrap();
        let beta = tempfile::tempdir().unwrap();
        for dir in [&alpha, &beta] {
            std::fs::write(
                dir.path().join(format!("{PROBE_FILE_PREFIX}{TOKEN}")),
                TOKEN,
            )
            .unwrap();
        }
        let podman = ScriptedPodman::new().ssh_output(ok_output());

        let image = image();
        let targets = [(alpha.path(), &image), (beta.path(), &image)];
        probe_batch_with_token(&podman, &targets, TOKEN)
            .await
            .expect("the grouped probe succeeds");

        let (a, b) = (alpha.path().display(), beta.path().display());
        assert_eq!(
            podman.calls(),
            vec![PodmanCall::Ssh {
                command: [
                    "podman",
                    "run",
                    "--rm",
                    "-i",
                    "--volume",
                    &format!("'{a}:{a}'"),
                    "--volume",
                    &format!("'{b}:{b}'"),
                    "--entrypoint",
                    "tee",
                    "docker.io/serversideup/php:8.4.23-frankenphp-v4.5.1",
                    &format!("'{a}/{PROBE_FILE_PREFIX}{TOKEN}'"),
                    &format!("'{b}/{PROBE_FILE_PREFIX}{TOKEN}'"),
                ]
                .iter()
                .map(ToString::to_string)
                .collect(),
                stdin: Some(TOKEN.as_bytes().to_vec()),
            }]
        );
        // Every token file is cleaned up.
        for dir in [&alpha, &beta] {
            assert!(
                !dir.path()
                    .join(format!("{PROBE_FILE_PREFIX}{TOKEN}"))
                    .exists()
            );
        }
    }

    #[tokio::test]
    async fn a_grouped_probe_blames_the_project_whose_write_stayed_vm_local() {
        // The run succeeded but one project's file never reached the host:
        // the read-back already names its project, no fallback needed.
        let alpha = tempfile::tempdir().unwrap();
        let beta = tempfile::tempdir().unwrap();
        std::fs::write(
            alpha.path().join(format!("{PROBE_FILE_PREFIX}{TOKEN}")),
            TOKEN,
        )
        .unwrap();
        let podman = ScriptedPodman::new().ssh_output(ok_output());

        let image = image();
        let targets = [(alpha.path(), &image), (beta.path(), &image)];
        let err = probe_batch_with_token(&podman, &targets, TOKEN)
            .await
            .expect_err("the VM-local write surfaces");

        assert!(matches!(
            err,
            ServiceError::WriteProbeFailed { path, detail }
                if path == beta.path().display().to_string()
                    && detail.contains("outside the shared mounts")
        ));
        assert_eq!(podman.calls().len(), 1);
    }

    #[tokio::test]
    async fn a_failed_grouped_run_attributes_the_fault_through_single_probes() {
        // The grouped stderr does not say which volume was refused: each
        // project is re-probed alone, and the first failing single probe
        // blames ITS project — the same per-project error the sequential
        // path produced.
        let alpha = tempfile::tempdir().unwrap();
        let beta = tempfile::tempdir().unwrap();
        let podman = ScriptedPodman::new()
            .ssh_output(CommandOutput {
                code: Some(126),
                stdout: String::new(),
                stderr: "Error: invalid volume".into(),
            })
            // The fallback single probe of alpha: the scripted run answers
            // OK but no host file appears, so the single probe's own
            // read-back blames alpha.
            .ssh_output(ok_output());

        let image = image();
        let targets = [(alpha.path(), &image), (beta.path(), &image)];
        let err = probe_batch_with_token(&podman, &targets, TOKEN)
            .await
            .expect_err("the attributed failure surfaces");

        assert!(matches!(
            err,
            ServiceError::WriteProbeFailed { path, .. }
                if path == alpha.path().display().to_string()
        ));
        assert_eq!(podman.calls().len(), 2);
    }

    #[tokio::test]
    async fn a_broken_boundary_fails_the_grouped_probe_without_a_fallback() {
        // Re-probing over a broken boundary attributes nothing: the
        // unavailable Machine surfaces directly.
        let alpha = tempfile::tempdir().unwrap();
        let beta = tempfile::tempdir().unwrap();
        let podman =
            ScriptedPodman::new().ssh_result(Err(command_failed("machine ssh", "not running")));

        let image = image();
        let targets = [(alpha.path(), &image), (beta.path(), &image)];
        let err = probe_batch_with_token(&podman, &targets, TOKEN)
            .await
            .expect_err("boundary failure surfaces");

        assert!(matches!(err, ServiceError::MachineUnavailable(d) if d.contains("not running")));
        assert_eq!(podman.calls().len(), 1);
    }

    #[tokio::test]
    async fn projects_with_distinct_images_are_probed_in_separate_runs() {
        // A write that succeeds under one image proves nothing about
        // another whose default user or permissions differ: the grouped
        // probe runs once per distinct pinned image, each project under
        // its own — bounded by the image count, not by N.
        let alpha = tempfile::tempdir().unwrap();
        let beta = tempfile::tempdir().unwrap();
        let gamma = tempfile::tempdir().unwrap();
        for dir in [&alpha, &beta, &gamma] {
            std::fs::write(
                dir.path().join(format!("{PROBE_FILE_PREFIX}{TOKEN}")),
                TOKEN,
            )
            .unwrap();
        }
        let php84 = image();
        let php83 = PinnedImage::new("docker.io/serversideup/php", "8.3.32-frankenphp-v4.5.1");
        let podman = ScriptedPodman::new()
            .ssh_output(ok_output()) // one run for both 8.4 projects
            .ssh_output(ok_output()); // one run for the 8.3 project

        let targets = [
            (alpha.path(), &php84),
            (beta.path(), &php83),
            (gamma.path(), &php84),
        ];
        probe_grouped_with_token(&podman, &targets, PROBE_RUN_LIMIT, TOKEN)
            .await
            .expect("both grouped probes succeed");

        let calls = podman.calls();
        assert_eq!(calls.len(), 2);
        // First group: the two 8.4 projects share one run, in target order.
        let (a, c) = (alpha.path().display(), gamma.path().display());
        assert!(matches!(
            &calls[0],
            PodmanCall::Ssh { command, .. }
                if command.contains(&"docker.io/serversideup/php:8.4.23-frankenphp-v4.5.1".to_string())
                    && command.contains(&format!("'{a}:{a}'"))
                    && command.contains(&format!("'{c}:{c}'"))
        ));
        // Second group: the lone 8.3 project keeps the single-run shape.
        let b = beta.path().display();
        assert!(matches!(
            &calls[1],
            PodmanCall::Ssh { command, .. }
                if command.contains(&"docker.io/serversideup/php:8.3.32-frankenphp-v4.5.1".to_string())
                    && command.contains(&format!("'{b}:{b}'"))
        ));
    }

    #[tokio::test]
    async fn a_group_larger_than_the_run_limit_is_chunked() {
        // The local podman argv carries one --volume and one file per
        // target: an unbounded list could hit the process argument limit,
        // so each group runs in bounded chunks.
        let alpha = tempfile::tempdir().unwrap();
        let beta = tempfile::tempdir().unwrap();
        let gamma = tempfile::tempdir().unwrap();
        for dir in [&alpha, &beta, &gamma] {
            std::fs::write(
                dir.path().join(format!("{PROBE_FILE_PREFIX}{TOKEN}")),
                TOKEN,
            )
            .unwrap();
        }
        let image = image();
        let podman = ScriptedPodman::new()
            .ssh_output(ok_output()) // chunk of two
            .ssh_output(ok_output()); // remainder of one

        let targets = [
            (alpha.path(), &image),
            (beta.path(), &image),
            (gamma.path(), &image),
        ];
        probe_grouped_with_token(&podman, &targets, 2, TOKEN)
            .await
            .expect("both chunks succeed");

        let calls = podman.calls();
        assert_eq!(calls.len(), 2);
        let (a, b, c) = (
            alpha.path().display(),
            beta.path().display(),
            gamma.path().display(),
        );
        assert!(matches!(
            &calls[0],
            PodmanCall::Ssh { command, .. }
                if command.contains(&format!("'{a}:{a}'"))
                    && command.contains(&format!("'{b}:{b}'"))
                    && !command.contains(&format!("'{c}:{c}'"))
        ));
        assert!(matches!(
            &calls[1],
            PodmanCall::Ssh { command, .. }
                if command.contains(&format!("'{c}:{c}'"))
        ));
    }

    #[tokio::test]
    async fn probing_a_single_project_keeps_the_single_run_shape() {
        // One project needs no batch: `probe_project_writes` delegates to
        // the single probe, whose command shape the tests above pin.
        let dir = tempfile::tempdir().unwrap();
        let podman = ScriptedPodman::new().ssh_output(CommandOutput {
            code: Some(126),
            stdout: String::new(),
            stderr: "Error: invalid volume".into(),
        });

        let image = image();
        let err = probe_project_writes(&podman, &[(dir.path(), &image)])
            .await
            .expect_err("the single probe's failure surfaces");

        assert!(matches!(err, ServiceError::WriteProbeFailed { .. }));
        assert_eq!(podman.calls().len(), 1);
    }
}
