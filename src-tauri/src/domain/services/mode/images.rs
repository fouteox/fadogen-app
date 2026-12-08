//! Explicit pre-pull of the pinned images (ADR 0015).
//!
//! Every image a Unit references is pinned to a full patch tag by the
//! compiled catalog, so nothing here talks to a registry to decide anything:
//! the Machine is asked which references it already holds, and the missing
//! ones are pulled one by one with progress events, instead of letting the
//! write probe or a `systemctl start` pull hundreds of megabytes implicitly,
//! in silence, while the native services are already stopped (issue #49).
//! The Units keep Quadlet's `Pull=missing` default as a safety net, harmless
//! on an immutable tag.

use crate::domain::services::error::{Result, ServiceError};
use crate::domain::units::model::{PinnedImage, Unit};
use crate::infra::podman::PodmanPort;
use crate::shared::constants::events;
use crate::shared::event_emitter::EventEmitter;
use crate::shared::events as typed_events;

use super::machine;

/// The pinned images `units` reference, deduplicated in first-seen order:
/// only containers carry an image, pods, networks and volumes reference
/// none.
pub fn pinned_images(units: &[Unit]) -> Vec<PinnedImage> {
    let mut images: Vec<PinnedImage> = Vec::new();
    for unit in units {
        if let Unit::Container(container) = unit
            && !images.contains(&container.image)
        {
            images.push(container.image.clone());
        }
    }
    images
}

/// Makes every image of `images` present in the Machine: the already-present
/// ones are left untouched (`podman image exists`), the missing ones are
/// pulled one by one, each announced by a `mode:image-pull-progress` event;
/// `mode:image-pull-complete` closes the batch, on failure too, so the UI
/// never keeps a stale progress display.
/// Refuses a PHP version the catalog pins no FrankenPHP image for: in
/// Container mode such a version cannot run, and a single unsupported row
/// refuses the WHOLE bulk pod resolution, every persistence path
/// validates through this guard before committing, under the mode switch
/// lock (review of PR #63). `name` is the project the version belongs to,
/// named by the error.
pub fn require_frankenphp_image(name: &str, version: &str) -> Result<()> {
    if crate::domain::units::catalog::frankenphp_image(version).is_none() {
        return Err(ServiceError::NoFrankenphpImage {
            name: name.to_string(),
            version: version.to_string(),
        });
    }
    Ok(())
}

/// [`require_frankenphp_image`] for the GLOBAL default version, which no
/// single project owns: every default-version project resolves its pod
/// image from it.
pub fn require_frankenphp_image_for_default(version: &str) -> Result<()> {
    if crate::domain::units::catalog::frankenphp_image(version).is_none() {
        return Err(ServiceError::NoFrankenphpImageForDefault {
            version: version.to_string(),
        });
    }
    Ok(())
}

/// The subset of `images` not actually present on the Machine (`podman
/// image exists`), no pull and no event. The callers that cannot pull,
/// under the mode switch lock, use it to tell an image a concurrent
/// gesture already ensured from one genuinely missing (review of PR #63).
///
/// `podman image exists` reports through its exit code: 0 present, 1
/// absent. Any other failure of the command is read as absent too, a pull
/// then either repairs it or surfaces the real story.
pub async fn missing_images(
    podman: &impl PodmanPort,
    images: &[PinnedImage],
) -> Result<Vec<String>> {
    let mut missing = Vec::new();
    for image in images {
        let reference = image.reference();
        match podman
            .ssh(&["podman", "image", "exists", &reference], None)
            .await
        {
            Ok(output) if output.success() => {}
            Ok(_) => missing.push(reference),
            Err(e) => return Err(machine::unavailable(e)),
        }
    }
    Ok(missing)
}

pub async fn ensure_images_present(
    podman: &impl PodmanPort,
    images: &[PinnedImage],
    emitter: &EventEmitter,
) -> Result<()> {
    let missing = missing_images(podman, images).await?;
    if missing.is_empty() {
        return Ok(());
    }

    // Each batch carries its own identity: two batches can overlap (the
    // deferred startup pull runs outside the mode switch lock, a switch can
    // start its own), and the completion of one must not clear the progress
    // display of the other. Starts at 1: 0 is the neutral re-publication
    // sentinel of the startup path.
    static NEXT_BATCH: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
    let batch = NEXT_BATCH.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let total = u32::try_from(missing.len()).unwrap_or(u32::MAX);
    let close_batch = || {
        emitter.emit_serialized(
            events::MODE_IMAGE_PULL_COMPLETE,
            &typed_events::ImagePullComplete { batch },
        );
    };
    for (index, reference) in (1..=total).zip(&missing) {
        emitter.emit_serialized(
            events::MODE_IMAGE_PULL_PROGRESS,
            &typed_events::ImagePullProgress {
                batch,
                reference: reference.clone(),
                index,
                total,
            },
        );
        match podman
            .ssh(&["podman", "pull", "--quiet", reference], None)
            .await
        {
            Ok(output) if output.success() => {}
            Ok(output) => {
                close_batch();
                return Err(ServiceError::ImagePullFailed {
                    reference: reference.clone(),
                    detail: pull_failure(&output.stderr),
                });
            }
            Err(e) => {
                close_batch();
                return Err(machine::unavailable(e));
            }
        }
    }
    close_batch();
    Ok(())
}

/// Why a pull failed, as Podman puts it: from its `Error:` line to the end.
/// `--quiet` leaves out the progress of every layer, but each retry still
/// logs a warning before the error. The whole output when no line opens with
/// `Error:`.
fn pull_failure(stderr: &str) -> String {
    let stderr = stderr.trim();
    let start = if stderr.starts_with("Error: ") {
        0
    } else {
        stderr.find("\nError: ").map_or(0, |index| index + 1)
    };
    stderr[start..].to_string()
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::domain::units::model::{ContainerUnit, NetworkUnit};
    use crate::infra::podman::CommandOutput;
    use crate::infra::podman::fake::{PodmanCall, ScriptedPodman, command_failed};

    fn mariadb_image() -> PinnedImage {
        PinnedImage::new("docker.io/library/mariadb", "11.8.3")
    }

    fn php_image() -> PinnedImage {
        PinnedImage::new("docker.io/serversideup/php", "8.4.28-frankenphp-v5.2.4")
    }

    fn ok_ssh() -> CommandOutput {
        CommandOutput {
            code: Some(0),
            ..Default::default()
        }
    }

    fn absent_ssh() -> CommandOutput {
        CommandOutput {
            code: Some(1),
            ..Default::default()
        }
    }

    /// Event emitter recording every (name, payload) pair it receives.
    #[expect(clippy::type_complexity, reason = "test-local recording sink")]
    fn recording_emitter() -> (EventEmitter, Arc<Mutex<Vec<(String, serde_json::Value)>>>) {
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink = events.clone();
        let emitter: EventEmitter = Arc::new(move |event: &str, payload: serde_json::Value| {
            sink.lock().unwrap().push((event.to_string(), payload));
        });
        (emitter, events)
    }

    #[test]
    fn pinned_images_come_from_containers_deduplicated_in_order() {
        // Two projects on the same PHP version reference the same image:
        // one pull serves both. Networks, pods and volumes carry no image.
        let units: Vec<Unit> = vec![
            NetworkUnit::new("fadogen").into(),
            ContainerUnit::new("fadogen-alpha-db", mariadb_image()).into(),
            ContainerUnit::new("fadogen-alpha-php", php_image()).into(),
            ContainerUnit::new("fadogen-beta-php", php_image()).into(),
        ];
        assert_eq!(pinned_images(&units), vec![mariadb_image(), php_image()]);
    }

    #[tokio::test]
    async fn missing_images_are_pulled_with_progress() {
        // MariaDB is already in the Machine, the PHP image is not: only the
        // missing one is pulled, announced by a progress event, and the
        // batch closes with a complete event.
        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // image exists mariadb: present
            .ssh_output(absent_ssh()) // image exists php: missing
            .ssh_output(ok_ssh()); // pull php
        let (emitter, events) = recording_emitter();

        ensure_images_present(&podman, &[mariadb_image(), php_image()], &emitter)
            .await
            .expect("pre-pull succeeds");

        assert_eq!(
            podman.calls(),
            vec![
                PodmanCall::ssh(&[
                    "podman",
                    "image",
                    "exists",
                    mariadb_image().reference().as_str()
                ]),
                PodmanCall::ssh(&[
                    "podman",
                    "image",
                    "exists",
                    "docker.io/serversideup/php:8.4.28-frankenphp-v5.2.4",
                ]),
                PodmanCall::ssh(&[
                    "podman",
                    "pull",
                    "--quiet",
                    "docker.io/serversideup/php:8.4.28-frankenphp-v5.2.4"
                ]),
            ]
        );
        let events = events.lock().unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].0, events::MODE_IMAGE_PULL_PROGRESS);
        let batch = events[0].1["batch"].as_u64().expect("a batch identity");
        assert!(batch >= 1, "0 is the re-publication sentinel");
        assert_eq!(
            events[0].1["reference"],
            "docker.io/serversideup/php:8.4.28-frankenphp-v5.2.4"
        );
        assert_eq!(events[0].1["index"], 1);
        assert_eq!(events[0].1["total"], 1);
        // The completion names the batch it closes: an overlapping batch's
        // completion must not clear this one's progress display.
        assert_eq!(events[1].0, events::MODE_IMAGE_PULL_COMPLETE);
        assert_eq!(events[1].1["batch"].as_u64(), Some(batch));
    }

    #[tokio::test]
    async fn present_images_are_not_pulled_and_emit_nothing() {
        // Nothing to fetch: no pull, and no event either, the UI has no
        // progress to show and no complete to wait for.
        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh())
            .ssh_output(ok_ssh());
        let (emitter, events) = recording_emitter();

        ensure_images_present(&podman, &[mariadb_image(), php_image()], &emitter)
            .await
            .expect("nothing to pull");

        assert_eq!(podman.calls().len(), 2);
        assert!(events.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_failed_pull_surfaces_and_closes_the_progress() {
        // The registry's CDN kept resetting the download: the failure names
        // the image and carries Podman's error without the retries logged
        // before it, and the complete event still closes the batch so the
        // UI never keeps a stale progress display.
        let podman = ScriptedPodman::new()
            .ssh_output(absent_ssh()) // image exists php: missing
            .ssh_output(CommandOutput {
                code: Some(125),
                stderr: "time=\"2026-12-08T12:08:20Z\" level=warning msg=\"Failed, retrying in 1s ... (1/3). Error: copying system image from manifest list: reading blob sha256:aa34: read: connection reset by peer\"\n\
                         Error: copying system image from manifest list: reading blob sha256:aa34: read: connection reset by peer\n"
                    .into(),
                ..Default::default()
            });
        let (emitter, events) = recording_emitter();

        let err = ensure_images_present(&podman, &[php_image()], &emitter)
            .await
            .expect_err("failed pull surfaces");

        assert!(matches!(
            err,
            ServiceError::ImagePullFailed { reference, detail }
                if reference == "docker.io/serversideup/php:8.4.28-frankenphp-v5.2.4"
                    && detail == "Error: copying system image from manifest list: reading blob sha256:aa34: read: connection reset by peer"
        ));
        let events = events.lock().unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].0, events::MODE_IMAGE_PULL_PROGRESS);
        assert_eq!(events[1].0, events::MODE_IMAGE_PULL_COMPLETE);
    }

    #[tokio::test]
    async fn a_broken_boundary_surfaces_as_machine_unavailable() {
        let podman =
            ScriptedPodman::new().ssh_result(Err(command_failed("machine ssh", "not running")));
        let (emitter, events) = recording_emitter();

        let err = ensure_images_present(&podman, &[php_image()], &emitter)
            .await
            .expect_err("boundary failure surfaces");

        assert!(matches!(err, ServiceError::MachineUnavailable(d) if d.contains("not running")));
        // The batch never announced anything: nothing to close.
        assert!(events.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_batch_of_several_missing_images_counts_its_progress() {
        let podman = ScriptedPodman::new()
            .ssh_output(absent_ssh()) // image exists mariadb: missing
            .ssh_output(absent_ssh()) // image exists php: missing
            .ssh_output(ok_ssh()) // pull mariadb
            .ssh_output(ok_ssh()); // pull php
        let (emitter, events) = recording_emitter();

        ensure_images_present(&podman, &[mariadb_image(), php_image()], &emitter)
            .await
            .expect("pre-pull succeeds");

        let events = events.lock().unwrap();
        let batch = events[0].1["batch"].as_u64().expect("a batch identity");
        assert_eq!(events[0].1["reference"], mariadb_image().reference());
        assert_eq!(events[0].1["index"], 1);
        assert_eq!(events[0].1["total"], 2);
        assert_eq!(
            events[1].1["reference"],
            "docker.io/serversideup/php:8.4.28-frankenphp-v5.2.4"
        );
        assert_eq!(events[1].1["index"], 2);
        assert_eq!(events[1].1["total"], 2);
        assert_eq!(events[1].1["batch"].as_u64(), Some(batch));
        assert_eq!(events[2].0, events::MODE_IMAGE_PULL_COMPLETE);
        assert_eq!(events[2].1["batch"].as_u64(), Some(batch));
    }

    #[test]
    fn a_pull_failure_keeps_podmans_error_to_the_end() {
        // An error spread over lines stays whole.
        assert_eq!(
            pull_failure(
                "Error: initializing source docker://php:9: reading manifest 9\nin docker.io/library/php: manifest unknown\n"
            ),
            "Error: initializing source docker://php:9: reading manifest 9\nin docker.io/library/php: manifest unknown"
        );
        // A warning naming an error inside its message opens no error line.
        assert_eq!(
            pull_failure(
                "time=\"t\" level=warning msg=\"Failed, retrying. Error: toomanyrequests\"\nError: toomanyrequests: rate limit"
            ),
            "Error: toomanyrequests: rate limit"
        );
        // Without an error line, the whole output is all there is to show.
        assert_eq!(
            pull_failure("  pinging container registry: connection refused\n"),
            "pinging container registry: connection refused"
        );
    }
}
