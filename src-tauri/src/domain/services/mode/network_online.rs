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
/// `rootless_network` role, for the user of `uid`: a drop-in that makes the
/// user's system service pull the target into the boot, then the target
/// started for the running session. The uid is written out like the role
/// writes it, so the commands mean the same pasted in a root shell.
fn repair_command(uid: u32) -> String {
    let drop_in_dir = format!("/etc/systemd/system/user@{uid}.service.d");
    [
        format!("sudo mkdir -p {drop_in_dir}"),
        format!(
            "printf '[Unit]\\nWants=network-online.target\\nAfter=network-online.target\\n' | sudo tee {drop_in_dir}/fadogen-network.conf >/dev/null"
        ),
        "sudo systemctl daemon-reload".to_string(),
        "sudo systemctl start network-online.target".to_string(),
    ]
    .join("\n")
}

/// Reads the target and returns the warning the mode status carries when it
/// is not active. Nothing is ever written.
///
/// `is-active` reports through its exit code, so a non-zero one is data: the
/// state it printed is what the warning carries. Only `active` with a zero
/// exit is what the wait service accepts. An answer without a state, a
/// missing `systemctl` or a boundary failure, says nothing about the target
/// and warns of nothing, which is logged.
///
/// The uid the repair names is only asked of a target that is not active,
/// by `id -u` like the role asks a server. A uid that cannot be read leaves
/// no repair to show and nothing to say, which is logged too.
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
    let uid = match podman.ssh(&["id", "-u"], None).await {
        Ok(output) if output.success() => output.stdout.trim().parse::<u32>().ok(),
        _ => None,
    };
    let Some(uid) = uid else {
        log::warn!("[NetworkOnline] `id -u` gave no uid, the repair cannot be shown");
        return None;
    };
    Some(HostWarning::NetworkOnlineInactive {
        command: repair_command(uid),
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

    fn whoami() -> PodmanCall {
        PodmanCall::ssh(&["id", "-u"])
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
        let podman = ScriptedPodman::on(Channel::Local)
            .ssh_output(output(3, "inactive\n", ""))
            .ssh_output(output(0, "1000\n", ""));

        assert_eq!(
            check(&podman).await,
            Some(HostWarning::NetworkOnlineInactive {
                command: repair_command(1000),
                state: "inactive".into(),
            })
        );
        assert_eq!(podman.calls(), vec![read(), whoami()]);
    }

    #[tokio::test]
    async fn any_state_the_wait_service_would_not_accept_warns() {
        for state in ["failed", "activating", "unknown"] {
            let podman = ScriptedPodman::on(Channel::Local)
                .ssh_output(output(3, &format!("{state}\n"), ""))
                .ssh_output(output(0, "1000\n", ""));

            assert_eq!(
                check(&podman).await,
                Some(HostWarning::NetworkOnlineInactive {
                    command: repair_command(1000),
                    state: state.into(),
                })
            );
            assert_eq!(podman.calls(), vec![read(), whoami()]);
        }
    }

    #[tokio::test]
    async fn a_uid_that_cannot_be_read_shows_no_repair_and_writes_nothing() {
        for answer in [output(127, "", "id: not found"), output(0, "admin\n", "")] {
            let podman = ScriptedPodman::on(Channel::Local)
                .ssh_output(output(3, "inactive\n", ""))
                .ssh_output(answer);

            assert_eq!(check(&podman).await, None);
            assert_eq!(podman.calls(), vec![read(), whoami()]);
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
        let repair = repair_command(1000);

        for line in ["Wants=network-online.target", "After=network-online.target"] {
            assert!(role.contains(line) && repair.contains(line));
        }
        assert!(role.contains("id -u {{ fadogen_target_user }}"));
        assert!(role.contains(
            "/etc/systemd/system/user@{{ rootless_network_uid.stdout | trim }}.service.d/fadogen-network.conf"
        ));
        assert!(repair.contains("/etc/systemd/system/user@1000.service.d/fadogen-network.conf"));
        assert!(role.contains("daemon_reload: true") && role.contains("state: started"));
        assert_eq!(
            repair.lines().skip(2).collect::<Vec<_>>(),
            [
                "sudo systemctl daemon-reload",
                "sudo systemctl start network-online.target"
            ]
        );
    }
}
