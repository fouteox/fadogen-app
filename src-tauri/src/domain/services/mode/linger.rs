//! The user's linger on a host that runs the Engine itself.
//!
//! Without it, closing the last session stops the user's systemd manager and
//! every pod with it, and nothing comes back at boot before a login: the
//! linger is what keeps a switched-on project on. The app turns it on itself,
//! where the Engine is made ready for a container project, and reads it again
//! at every launch that has one.
//!
//! The linger is only ever written when it reads as missing, and a failure
//! never refuses anything: it becomes a [`HostWarning`] of the mode status.
//! A host on [`Channel::Machine`] has no linger to keep, the Machine's own
//! user carries it, and no command runs there at all.

use crate::domain::servers::provisioning::shell_quote;
use crate::domain::services::mode::model::HostWarning;
use crate::infra::podman::{Channel, CommandOutput, PodmanPort};

/// Makes sure the linger of the user running the app is on, and returns the
/// warning the mode status carries when it is not and could not be turned on.
///
/// The user is the one the channel's own shell answers to, asked by `id -un`
/// like the provisioning asks a server: `loginctl` then runs at the same end
/// as the name it is given. A user that cannot be named leaves nothing to
/// read and nothing to say, which is logged.
pub async fn ensure(podman: &impl PodmanPort) -> Option<HostWarning> {
    if podman.channel() == Channel::Machine {
        return None;
    }
    let user = match run(podman, &["id", "-un"]).await {
        Ok(output) if !output.stdout.trim().is_empty() => output.stdout.trim().to_string(),
        Ok(_) => {
            log::warn!("[Linger] `id -un` named no user, the linger is left unread");
            return None;
        }
        Err(detail) => {
            log::warn!("[Linger] User not named, the linger is left unread: {detail}");
            return None;
        }
    };
    let quoted_user = shell_quote(&user);
    let logged_warning = |stderr: String| {
        log::warn!("[Linger] Linger of {user} not known to be on: {stderr}");
        Some(HostWarning::LingerDisabled {
            command: format!("sudo loginctl enable-linger {quoted_user}"),
            stderr,
        })
    };

    // Written only when it reads as missing: an unreadable linger is not
    // known to be off, so it warns and writes nothing.
    match run(
        podman,
        &["loginctl", "show-user", &quoted_user, "-p", "Linger"],
    )
    .await
    {
        Ok(output) => match read_linger(&output.stdout) {
            Some(true) => return None,
            Some(false) => {}
            None => return logged_warning(output.stdout.trim().to_string()),
        },
        Err(detail) => return logged_warning(detail),
    }
    // The form the bench measured: without an argument `loginctl` targets
    // the calling user, which polkit lets through as `set-self-linger`.
    match run(podman, &["loginctl", "enable-linger"]).await {
        Ok(_) => {
            log::info!("[Linger] Linger of {user} turned on");
            None
        }
        Err(detail) => logged_warning(detail),
    }
}

/// Runs `command` over the port, folding a boundary failure and a non-zero
/// exit into the one detail a warning shows: the trimmed stderr, or the
/// boundary's own message.
async fn run(podman: &impl PodmanPort, command: &[&str]) -> Result<CommandOutput, String> {
    match podman.ssh(command, None).await {
        Ok(output) if output.success() => Ok(output),
        Ok(output) => Err(output.stderr.trim().to_string()),
        Err(e) => Err(e.to_string()),
    }
}

/// The `Linger=` line of `loginctl show-user -p Linger`, `None` when the
/// output carries no such line or another value than `yes` and `no`.
fn read_linger(stdout: &str) -> Option<bool> {
    stdout
        .lines()
        .find_map(|line| match line.trim().strip_prefix("Linger=")? {
            "yes" => Some(true),
            "no" => Some(false),
            _ => None,
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infra::podman::PodmanError;
    use crate::infra::podman::fake::{PodmanCall, ScriptedPodman};

    fn output(code: i32, stdout: &str, stderr: &str) -> CommandOutput {
        CommandOutput {
            code: Some(code),
            stdout: stdout.into(),
            stderr: stderr.into(),
        }
    }

    fn user_named(podman: ScriptedPodman, name: &str) -> ScriptedPodman {
        podman.ssh_output(output(0, &format!("{name}\n"), ""))
    }

    fn whoami() -> PodmanCall {
        PodmanCall::ssh(&["id", "-un"])
    }

    fn read_of(word: &str) -> PodmanCall {
        PodmanCall::ssh(&["loginctl", "show-user", word, "-p", "Linger"])
    }

    fn enable() -> PodmanCall {
        PodmanCall::ssh(&["loginctl", "enable-linger"])
    }

    #[tokio::test]
    async fn a_machine_host_never_runs_a_command() {
        // Nothing is scripted: any command would panic.
        let podman = ScriptedPodman::new();

        assert_eq!(ensure(&podman).await, None);
        assert!(podman.calls().is_empty());
    }

    #[tokio::test]
    async fn an_active_linger_is_read_and_never_written() {
        let podman = user_named(ScriptedPodman::on(Channel::Local), "admin").ssh_output(output(
            0,
            "Linger=yes\n",
            "",
        ));

        assert_eq!(ensure(&podman).await, None);
        assert_eq!(podman.calls(), vec![whoami(), read_of("'admin'")]);
    }

    #[tokio::test]
    async fn a_missing_linger_is_read_then_enabled() {
        let podman = user_named(ScriptedPodman::on(Channel::Local), "admin")
            .ssh_output(output(0, "Linger=no\n", ""))
            .ssh_output(output(0, "", ""));

        assert_eq!(ensure(&podman).await, None);
        assert_eq!(podman.calls(), vec![whoami(), read_of("'admin'"), enable()]);
    }

    #[tokio::test]
    async fn the_user_name_survives_the_shell_that_re_splits_the_command() {
        let podman = user_named(ScriptedPodman::on(Channel::Local), "o'neil; reboot")
            .ssh_output(output(0, "Linger=yes\n", ""));

        ensure(&podman).await;

        assert_eq!(
            podman.calls(),
            vec![whoami(), read_of("'o'\\''neil; reboot'")]
        );
    }

    #[tokio::test]
    async fn a_refused_activation_becomes_a_warning_whatever_the_exit_code() {
        for code in [1, 126, 255] {
            let podman = user_named(ScriptedPodman::on(Channel::Local), "admin")
                .ssh_output(output(0, "Linger=no\n", ""))
                .ssh_output(output(code, "", "Could not enable linger: refused\n"));

            assert_eq!(
                ensure(&podman).await,
                Some(HostWarning::LingerDisabled {
                    command: "sudo loginctl enable-linger 'admin'".into(),
                    stderr: "Could not enable linger: refused".into(),
                })
            );
        }
    }

    #[tokio::test]
    async fn an_activation_that_cannot_run_becomes_a_warning_too() {
        let podman = user_named(ScriptedPodman::on(Channel::Local), "admin")
            .ssh_output(output(0, "Linger=no\n", ""))
            .ssh_result(Err(PodmanError::Timeout {
                command: "loginctl".into(),
            }));

        assert_eq!(
            ensure(&podman).await,
            Some(HostWarning::LingerDisabled {
                command: "sudo loginctl enable-linger 'admin'".into(),
                stderr: "`podman loginctl` timed out".into(),
            })
        );
    }

    #[tokio::test]
    async fn an_unreadable_linger_warns_without_writing() {
        let podman = user_named(ScriptedPodman::on(Channel::Local), "admin").ssh_output(output(
            1,
            "",
            "Failed to get user: no such user\n",
        ));

        assert_eq!(
            ensure(&podman).await,
            Some(HostWarning::LingerDisabled {
                command: "sudo loginctl enable-linger 'admin'".into(),
                stderr: "Failed to get user: no such user".into(),
            })
        );
        assert_eq!(podman.calls(), vec![whoami(), read_of("'admin'")]);
    }

    #[tokio::test]
    async fn a_user_that_cannot_be_named_reads_and_writes_nothing() {
        let podman =
            ScriptedPodman::on(Channel::Local).ssh_output(output(127, "", "id: not found"));

        assert_eq!(ensure(&podman).await, None);
        assert_eq!(podman.calls(), vec![whoami()]);
    }
}
