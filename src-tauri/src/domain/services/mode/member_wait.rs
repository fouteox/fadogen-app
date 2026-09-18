//! The bounded wait for a pod member to leave `activating`.
//!
//! A project gesture drives the service of the pod alone, and the members
//! start behind it. Over a Machine the round trip of every call hid that
//! window; on a local host the gesture reads a member before it has settled
//! (issues #203 and #204). Whoever needs a member therefore waits for it
//! here, by rereading `is-active`, within the start timeout the member's
//! own Unit writes.

use std::time::Duration;

use crate::infra::podman::PodmanPort;

/// How often a member still `activating` is read again.
const POLL: Duration = Duration::from_millis(250);

/// The state a member settled in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Settled {
    Active,
    Inactive,
    Failed,
}

/// Why no settled state can be told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Unsettled {
    /// The read itself did not land.
    Unobserved,
    /// The member was still `activating` when its start timeout ran out.
    TimedOut(Duration),
    /// The member answered a state this wait does not know.
    Indeterminate,
}

impl Unsettled {
    /// What a wait that ran out says of `subject`, in the words both of its
    /// callers surface.
    pub(super) fn still_activating(subject: &str, bound: Duration) -> String {
        format!("{subject} was still activating after {} s", bound.as_secs())
    }
}

/// Rereads `service` until it leaves `activating`, for `bound` at most.
pub(super) async fn settled(
    podman: &impl PodmanPort,
    service: &str,
    bound: Duration,
) -> Result<Settled, Unsettled> {
    let deadline = tokio::time::Instant::now() + bound;
    loop {
        let output = podman
            .systemctl_user(&["is-active", service])
            .await
            .map_err(|_| Unsettled::Unobserved)?;
        match output.stdout.trim() {
            "active" if output.success() => return Ok(Settled::Active),
            "inactive" if output.code == Some(3) => return Ok(Settled::Inactive),
            "failed" if output.code == Some(3) => return Ok(Settled::Failed),
            "activating" => {
                if tokio::time::Instant::now() >= deadline {
                    return Err(Unsettled::TimedOut(bound));
                }
                tokio::time::sleep(POLL).await;
            }
            _ => return Err(Unsettled::Indeterminate),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infra::podman::CommandOutput;
    use crate::infra::podman::fake::{PodmanCall, ScriptedPodman};

    const SERVICE: &str = "fadogen-myapp-db.service";
    const BOUND: Duration = Duration::from_secs(90);

    fn answer(state: &str, code: i32) -> CommandOutput {
        CommandOutput {
            code: Some(code),
            stdout: format!("{state}\n"),
            stderr: String::new(),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_activating_member_is_read_again_until_it_is_active() {
        let podman = ScriptedPodman::new()
            .ssh_output(answer("activating", 3))
            .ssh_output(answer("activating", 3))
            .ssh_output(answer("active", 0));

        assert_eq!(settled(&podman, SERVICE, BOUND).await, Ok(Settled::Active));
        assert_eq!(
            podman.calls(),
            vec![PodmanCall::ssh(&["systemctl", "--user", "is-active", SERVICE]); 3],
            "the wait is nothing but rereads of the same command"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn an_activating_member_that_fails_settles_as_failed() {
        let podman = ScriptedPodman::new()
            .ssh_output(answer("activating", 3))
            .ssh_output(answer("failed", 3));

        assert_eq!(settled(&podman, SERVICE, BOUND).await, Ok(Settled::Failed));
    }

    #[tokio::test(start_paused = true)]
    async fn a_stopped_member_settles_at_the_first_read() {
        let podman = ScriptedPodman::new().ssh_output(answer("inactive", 3));

        let before = tokio::time::Instant::now();
        assert_eq!(
            settled(&podman, SERVICE, BOUND).await,
            Ok(Settled::Inactive)
        );
        assert_eq!(
            before.elapsed(),
            Duration::ZERO,
            "a settled member costs no pause"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_member_activating_past_its_start_timeout_names_the_wait() {
        let bound = Duration::from_secs(2);
        let mut podman = ScriptedPodman::new();
        // One read at the start, then one per pause until the bound.
        for _ in 0..=bound.as_millis() / POLL.as_millis() {
            podman = podman.ssh_output(answer("activating", 3));
        }

        let before = tokio::time::Instant::now();
        assert_eq!(
            settled(&podman, SERVICE, bound).await,
            Err(Unsettled::TimedOut(bound))
        );
        assert_eq!(before.elapsed(), bound, "the wait stops at the bound");
    }

    #[tokio::test(start_paused = true)]
    async fn a_state_the_wait_does_not_know_stays_indeterminate() {
        let podman = ScriptedPodman::new().ssh_output(answer("deactivating", 3));

        assert_eq!(
            settled(&podman, SERVICE, BOUND).await,
            Err(Unsettled::Indeterminate)
        );
    }
}
