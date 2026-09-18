//! The system `network-online.target` on a host that runs the Engine itself.
//!
//! Every service Quadlet generates waits for
//! `podman-user-wait-network-online.service`, a oneshot that loops on
//! `systemctl is-active network-online.target` for 90 s. On a host where
//! nothing pulls that target in, every pod still starts, 90 s late. The app
//! has no root and repairs nothing: it reads the target with the very command
//! the wait service loops on, and an inactive one becomes a [`HostWarning`]
//! of the mode status. A host on [`Channel::Machine`] is never read.

use crate::domain::services::mode::model::HostWarning;
use crate::infra::podman::{Channel, PodmanPort};

/// The repair the provisioning applies to a server as root, in its
/// `rootless_network` role: a drop-in that makes the user's system service
/// pull the target into the boot, then the target started for the running
/// session. `$(id -u)` is expanded by the shell the commands are pasted in,
/// before `sudo`, so the drop-in lands on the user who runs the pods.
const REPAIR_COMMAND: &str = "\
sudo mkdir -p /etc/systemd/system/user@$(id -u).service.d
printf '[Unit]\\nWants=network-online.target\\nAfter=network-online.target\\n' | sudo tee /etc/systemd/system/user@$(id -u).service.d/fadogen-network.conf
sudo systemctl daemon-reload
sudo systemctl start network-online.target";

/// Reads the target and returns the warning the mode status carries when it
/// is not active. Nothing is ever written.
///
/// `is-active` reports through its exit code, so a non-zero one is data: the
/// state it printed is what the warning carries. Only `active` with a zero
/// exit is what the wait service accepts. An answer without a state, a
/// missing `systemctl` or a boundary failure, says nothing about the target
/// and warns of nothing, which is logged.
pub async fn check(podman: &impl PodmanPort) -> Option<HostWarning> {
    if podman.channel() == Channel::Machine {
        return None;
    }
    let output = match podman
        .ssh(&["systemctl", "is-active", "network-online.target"], None)
        .await
    {
        Ok(output) => output,
        Err(e) => {
            log::warn!("[NetworkOnline] network-online.target is left unread: {e}");
            return None;
        }
    };
    let state = output.stdout.trim();
    if state.is_empty() {
        log::warn!(
            "[NetworkOnline] network-online.target is left unread: {}",
            output.stderr.trim()
        );
        return None;
    }
    if output.success() && state == "active" {
        return None;
    }
    log::warn!("[NetworkOnline] network-online.target is {state}, every pod starts 90 s late");
    Some(HostWarning::NetworkOnlineInactive {
        command: REPAIR_COMMAND.into(),
        state: state.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infra::podman::fake::{PodmanCall, ScriptedPodman};
    use crate::infra::podman::{CommandOutput, PodmanError};

    fn output(code: i32, stdout: &str, stderr: &str) -> CommandOutput {
        CommandOutput {
            code: Some(code),
            stdout: stdout.into(),
            stderr: stderr.into(),
        }
    }

    /// The system manager is the one asked: `systemctl_user` would prefix
    /// `--user`, and the target the wait service loops on is a system one.
    fn read() -> PodmanCall {
        PodmanCall::ssh(&["systemctl", "is-active", "network-online.target"])
    }

    #[tokio::test]
    async fn a_machine_host_never_runs_a_command() {
        // Nothing is scripted: any command would panic.
        let podman = ScriptedPodman::new();

        assert_eq!(check(&podman).await, None);
        assert!(podman.calls().is_empty());
    }

    #[tokio::test]
    async fn an_active_target_is_read_and_warns_of_nothing() {
        let podman = ScriptedPodman::on(Channel::Local).ssh_output(output(0, "active\n", ""));

        assert_eq!(check(&podman).await, None);
        assert_eq!(podman.calls(), vec![read()]);
    }

    #[tokio::test]
    async fn an_inactive_target_is_read_and_becomes_a_warning() {
        // `is-active` answers 3 for an inactive unit: data, not an error.
        let podman = ScriptedPodman::on(Channel::Local).ssh_output(output(3, "inactive\n", ""));

        assert_eq!(
            check(&podman).await,
            Some(HostWarning::NetworkOnlineInactive {
                command: REPAIR_COMMAND.into(),
                state: "inactive".into(),
            })
        );
        assert_eq!(podman.calls(), vec![read()]);
    }

    #[tokio::test]
    async fn any_state_the_wait_service_would_not_accept_warns() {
        for state in ["failed", "activating", "unknown"] {
            let podman =
                ScriptedPodman::on(Channel::Local).ssh_output(output(3, &format!("{state}\n"), ""));

            assert_eq!(
                check(&podman).await,
                Some(HostWarning::NetworkOnlineInactive {
                    command: REPAIR_COMMAND.into(),
                    state: state.into(),
                })
            );
            assert_eq!(podman.calls(), vec![read()]);
        }
    }

    #[tokio::test]
    async fn a_target_that_cannot_be_read_warns_of_nothing_and_writes_nothing() {
        let unanswered =
            ScriptedPodman::on(Channel::Local).ssh_output(output(127, "", "systemctl: not found"));
        let unreachable =
            ScriptedPodman::on(Channel::Local).ssh_result(Err(PodmanError::Timeout {
                command: "systemctl".into(),
            }));

        for podman in [unanswered, unreachable] {
            assert_eq!(check(&podman).await, None);
            assert_eq!(podman.calls(), vec![read()]);
        }
    }

    #[test]
    fn the_repair_is_the_one_of_the_provisioning_role() {
        let role = include_str!("../../../../ansible/roles/rootless_network/tasks/main.yml");

        for line in ["Wants=network-online.target", "After=network-online.target"] {
            assert!(role.contains(line) && REPAIR_COMMAND.contains(line));
        }
        assert!(role.contains(
            "/etc/systemd/system/user@{{ rootless_network_uid.stdout | trim }}.service.d/fadogen-network.conf"
        ));
        assert!(
            REPAIR_COMMAND
                .contains("/etc/systemd/system/user@$(id -u).service.d/fadogen-network.conf")
        );
        assert!(role.contains("daemon_reload: true") && role.contains("state: started"));
        assert!(REPAIR_COMMAND.contains("sudo systemctl daemon-reload"));
        assert!(REPAIR_COMMAND.contains("sudo systemctl start network-online.target"));
    }
}
