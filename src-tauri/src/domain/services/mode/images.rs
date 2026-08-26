//! Explicit pre-pull of the pinned images (ADR 0015).
//!
//! Every image a Unit references is pinned to a full patch tag by the
//! compiled catalog, so nothing here talks to a registry to decide anything:
//! the Machine is asked which references it already holds, and the missing
//! ones are pulled one by one with progress events — instead of letting the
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
/// only containers carry an image — pods, networks and volumes reference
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
/// `mode:image-pull-complete` closes the batch — on failure too, so the UI
/// never keeps a stale progress display.
pub async fn ensure_images_present(
    podman: &impl PodmanPort,
    images: &[PinnedImage],
    emitter: &EventEmitter,
) -> Result<()> {
    // `podman image exists` reports through its exit code: 0 present, 1
    // absent. Any other failure of the command is read as absent too — the
    // pull below then either repairs it or surfaces the real story.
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
    if missing.is_empty() {
        return Ok(());
    }

    let total = u32::try_from(missing.len()).unwrap_or(u32::MAX);
    let close_batch = || {
        emitter.emit_serialized(
            events::MODE_IMAGE_PULL_COMPLETE,
            &typed_events::ImagePullComplete,
        );
    };
    for (index, reference) in (1..=total).zip(&missing) {
        emitter.emit_serialized(
            events::MODE_IMAGE_PULL_PROGRESS,
            &typed_events::ImagePullProgress {
                reference: reference.clone(),
                index,
                total,
            },
        );
        match podman.ssh(&["podman", "pull", reference], None).await {
            Ok(output) if output.success() => {}
            Ok(output) => {
                close_batch();
                return Err(ServiceError::ImagePullFailed {
                    reference: reference.clone(),
                    detail: output.stderr.trim().to_string(),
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

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::domain::units::model::{ContainerUnit, NetworkUnit};
    use crate::infra::podman::CommandOutput;
    use crate::infra::podman::fake::{PodmanCall, ScriptedPodman, command_failed};

    fn mailpit_image() -> PinnedImage {
        PinnedImage::new("docker.io/axllent/mailpit", "v1.30.1")
    }

    fn php_image() -> PinnedImage {
        PinnedImage::new("docker.io/serversideup/php", "8.4.24-frankenphp")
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
            NetworkUnit::new("spin").into(),
            ContainerUnit::new("mailpit", mailpit_image()).into(),
            ContainerUnit::new("spin-alpha-php", php_image()).into(),
            ContainerUnit::new("spin-beta-php", php_image()).into(),
        ];
        assert_eq!(pinned_images(&units), vec![mailpit_image(), php_image()]);
    }

    #[tokio::test]
    async fn missing_images_are_pulled_with_progress() {
        // Mailpit is already in the Machine, the PHP image is not: only the
        // missing one is pulled, announced by a progress event, and the
        // batch closes with a complete event.
        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh()) // image exists mailpit: present
            .ssh_output(absent_ssh()) // image exists php: missing
            .ssh_output(ok_ssh()); // pull php
        let (emitter, events) = recording_emitter();

        ensure_images_present(&podman, &[mailpit_image(), php_image()], &emitter)
            .await
            .expect("pre-pull succeeds");

        assert_eq!(
            podman.calls(),
            vec![
                PodmanCall::ssh(&[
                    "podman",
                    "image",
                    "exists",
                    "docker.io/axllent/mailpit:v1.30.1"
                ]),
                PodmanCall::ssh(&[
                    "podman",
                    "image",
                    "exists",
                    "docker.io/serversideup/php:8.4.24-frankenphp",
                ]),
                PodmanCall::ssh(&[
                    "podman",
                    "pull",
                    "docker.io/serversideup/php:8.4.24-frankenphp"
                ]),
            ]
        );
        assert_eq!(
            *events.lock().unwrap(),
            vec![
                (
                    events::MODE_IMAGE_PULL_PROGRESS.to_string(),
                    serde_json::json!({
                        "reference": "docker.io/serversideup/php:8.4.24-frankenphp",
                        "index": 1,
                        "total": 1,
                    }),
                ),
                (
                    events::MODE_IMAGE_PULL_COMPLETE.to_string(),
                    serde_json::Value::Null,
                ),
            ]
        );
    }

    #[tokio::test]
    async fn present_images_are_not_pulled_and_emit_nothing() {
        // Nothing to fetch: no pull, and no event either — the UI has no
        // progress to show and no complete to wait for.
        let podman = ScriptedPodman::new()
            .ssh_output(ok_ssh())
            .ssh_output(ok_ssh());
        let (emitter, events) = recording_emitter();

        ensure_images_present(&podman, &[mailpit_image(), php_image()], &emitter)
            .await
            .expect("nothing to pull");

        assert_eq!(podman.calls().len(), 2);
        assert!(events.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_failed_pull_surfaces_and_closes_the_progress() {
        // The registry refused (offline, rate-limited): the failure names
        // the image, and the complete event still closes the batch so the
        // UI never keeps a stale progress display.
        let podman = ScriptedPodman::new()
            .ssh_output(absent_ssh()) // image exists php: missing
            .ssh_output(CommandOutput {
                code: Some(125),
                stderr: "pinging container registry: connection refused".into(),
                ..Default::default()
            });
        let (emitter, events) = recording_emitter();

        let err = ensure_images_present(&podman, &[php_image()], &emitter)
            .await
            .expect_err("failed pull surfaces");

        assert!(matches!(
            err,
            ServiceError::ImagePullFailed { reference, detail }
                if reference == "docker.io/serversideup/php:8.4.24-frankenphp"
                    && detail.contains("connection refused")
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
            .ssh_output(absent_ssh()) // image exists mailpit: missing
            .ssh_output(absent_ssh()) // image exists php: missing
            .ssh_output(ok_ssh()) // pull mailpit
            .ssh_output(ok_ssh()); // pull php
        let (emitter, events) = recording_emitter();

        ensure_images_present(&podman, &[mailpit_image(), php_image()], &emitter)
            .await
            .expect("pre-pull succeeds");

        let events = events.lock().unwrap();
        assert_eq!(
            events[0].1,
            serde_json::json!({
                "reference": "docker.io/axllent/mailpit:v1.30.1",
                "index": 1,
                "total": 2,
            })
        );
        assert_eq!(
            events[1].1,
            serde_json::json!({
                "reference": "docker.io/serversideup/php:8.4.24-frankenphp",
                "index": 2,
                "total": 2,
            })
        );
        assert_eq!(events[2].0, events::MODE_IMAGE_PULL_COMPLETE);
    }
}
