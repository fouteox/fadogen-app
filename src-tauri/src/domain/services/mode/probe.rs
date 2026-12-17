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
use crate::domain::services::error::{Result, ServiceError};
use crate::domain::units::model::PinnedImage;
use crate::infra::podman::PodmanPort;
use crate::shared::shell::Script;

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

/// A stale probe must remain distinguishable after a process restart,
/// even on a host whose clock has gone backwards.
fn fresh_token() -> String {
    uuid::Uuid::new_v4().simple().to_string()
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
    // Every value is a variable of the script the port runs, so none is
    // re-split and none needs quoting. A `:` in the path makes the --volume
    // flag malformed, which podman itself refuses: exactly the failure the
    // probe exists to surface. tee as the entrypoint takes the token on
    // standard input, so no shell runs inside the container. The mount
    // carries the relabel the PHP member mounts the project with on this
    // channel, read from the source the member Unit reads.
    let options = project_mount_relabel(podman.channel())
        .map(|relabel| format!(":{relabel}"))
        .unwrap_or_default();
    // The tree is mounted under the name the platform gives it where the
    // Engine runs, on both sides of the volume, read from the source the
    // member Unit reads. The host reads the file back by its own path.
    let machine_path = platform.machine_path(path)?;
    let file_name = format!("{PROBE_FILE_PREFIX}{token}");
    let mut script = Script::new();
    script
        .var("TOKEN", token)?
        .var("VOLUME", format!("{machine_path}:{machine_path}{options}"))?
        .var("IMAGE", image.reference())?
        .var("TARGET", format!("{machine_path}/{file_name}"))?;
    // The probe writes as the user the PHP member runs as on this channel,
    // read from the source the member Unit reads: under any other user it
    // would judge a write the pod never performs.
    match php_member_user(podman.channel()) {
        Some(user) => {
            script.var("PROBE_USER", user.to_string())?.line(
                "printf '%s' \"$TOKEN\" | podman run --rm -i --user \"$PROBE_USER\" --volume \
                 \"$VOLUME\" --entrypoint tee \"$IMAGE\" \"$TARGET\"",
            );
        }
        None => {
            script.line(
                "printf '%s' \"$TOKEN\" | podman run --rm -i --volume \"$VOLUME\" --entrypoint \
                 tee \"$IMAGE\" \"$TARGET\"",
            );
        }
    }
    let host_file = path.join(&file_name);
    match podman.run_script(&script).await {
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
mod tests;
