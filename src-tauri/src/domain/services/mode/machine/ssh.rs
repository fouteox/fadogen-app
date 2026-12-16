use super::*;

/// How many times, and how far apart, a Machine read running is asked to
/// answer its ssh before it is called unreachable: a single refusal must
/// not restart a Machine whose pods run.
pub(super) const SSH_PROBE_ATTEMPTS: u32 = 3;
const SSH_PROBE_PAUSE: std::time::Duration = std::time::Duration::from_secs(1);

/// Whether the Machine read running answers its ssh. gvproxy carries the
/// ssh port of the VM: a gvproxy that died alone leaves the VM running,
/// Podman still reading the Machine `running`, and every command refused,
/// the pods' published ports with them (issue #364).
pub(super) async fn answers_ssh(podman: &impl PodmanPort) -> bool {
    for attempt in 1..=SSH_PROBE_ATTEMPTS {
        match podman.ssh(&["true"], None).await {
            Ok(output) if output.success() => return true,
            Ok(output) => log::warn!(
                "[Machine] The running Machine refused ssh ({attempt}/{SSH_PROBE_ATTEMPTS}): {}",
                output.stderr.trim()
            ),
            Err(e) => log::warn!(
                "[Machine] The running Machine refused ssh ({attempt}/{SSH_PROBE_ATTEMPTS}): {e}"
            ),
        }
        if attempt < SSH_PROBE_ATTEMPTS {
            tokio::time::sleep(SSH_PROBE_PAUSE).await;
        }
    }
    false
}

/// Brings back a Machine read running that refuses its ssh: nothing can
/// reach it any more, its pods included, so it is stopped, which takes its
/// VM down, then started like any stopped Machine, which first stops the
/// gvproxy a dead VM leaves behind. A Machine that still refuses its ssh
/// once started again is named, never mistaken for a ready one.
pub(super) async fn restart_unreachable(
    podman: &impl PodmanPort,
    emitter: &EventEmitter,
    boot_token_dir: Option<&std::path::Path>,
) -> Result<()> {
    log::warn!("[Machine] The default Machine reads running but refuses ssh: restarting it");
    write_boot_token(boot_token_dir);
    if let Err(e) = podman.stop_default_machine().await {
        // The stop can take the VM down and still fail on what it cleans
        // up after it, gvproxy first: a Machine read stopped is what the
        // restart needs, whatever the command answered.
        if observe(podman).await.map_err(unavailable)? != MachineState::Stopped {
            return Err(ServiceError::MachineUnreachable(format!(
                "it could not be stopped to be started again: {e}"
            )));
        }
        log::warn!("[Machine] The stop failed but the Machine reads stopped, starting it: {e}");
    }
    emit_state(emitter, MachineState::Stopped);
    start(podman, emitter).await?;

    require_ssh(podman).await
}

pub(super) async fn require_ssh(podman: &impl PodmanPort) -> Result<()> {
    if answers_ssh(podman).await {
        Ok(())
    } else {
        Err(ServiceError::MachineUnreachable(
            "it still refuses ssh after starting".into(),
        ))
    }
}
