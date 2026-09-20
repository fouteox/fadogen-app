//! The networking mode of a default Machine the app did not create.
//!
//! Under WSL the host gateway only exists when the Machine runs with
//! user-mode networking: without it no address reaches the Windows loopback,
//! and no pod joins the shared native services. The app creates its Machine
//! that way, but a Machine that was there before may run without it. The app
//! reads the mode and an absent one becomes a [`HostWarning`] of the mode
//! status. It never changes it: `podman machine set` refuses a Machine that
//! is not stopped, the boundary has no stop operation, and the Machine
//! carries the user's own containers (ADR 0025). On a host where the mode is
//! not a choice the port answers without running anything.

use crate::domain::services::mode::model::HostWarning;
use crate::infra::podman::PodmanPort;

/// What turns the mode on, left to the user: the stop it starts with takes
/// every container of the Machine down, theirs included. `podman machine`
/// targets the default Machine when no name is given.
const REPAIR_COMMAND: &str =
    "podman machine stop\npodman machine set --user-mode-networking\npodman machine start";

/// Reads the mode and returns the warning the mode status carries when the
/// default Machine runs without it. Nothing is ever written.
///
/// A Machine that cannot be inspected, an absent one first, says nothing
/// about its mode and warns of nothing, which is logged.
pub async fn check(podman: &impl PodmanPort) -> Option<HostWarning> {
    match podman.default_machine_user_mode_networking().await {
        Ok(None | Some(true)) => None,
        Ok(Some(false)) => {
            log::warn!(
                "[Machine] The default Machine runs without user-mode networking, no pod reaches the host"
            );
            Some(HostWarning::UserModeNetworkingOff {
                command: REPAIR_COMMAND.into(),
            })
        }
        Err(e) => {
            log::warn!("[Machine] The networking mode of the default Machine is left unread: {e}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infra::podman::fake::{PodmanCall, ScriptedPodman, command_failed};

    #[tokio::test]
    async fn a_machine_without_the_mode_warns_with_the_gesture_left_to_the_user() {
        let podman = ScriptedPodman::new().user_mode_networking(Ok(Some(false)));

        let warning = check(&podman).await;

        assert_eq!(
            warning,
            Some(HostWarning::UserModeNetworkingOff {
                command: "podman machine stop\npodman machine set --user-mode-networking\npodman machine start".into(),
            })
        );
        // Read only: the Machine is neither stopped, set nor recreated.
        assert_eq!(podman.calls(), vec![PodmanCall::UserModeNetworking]);
    }

    #[tokio::test]
    async fn a_machine_with_the_mode_warns_of_nothing() {
        let podman = ScriptedPodman::new().user_mode_networking(Ok(Some(true)));
        assert_eq!(check(&podman).await, None);
    }

    #[tokio::test]
    async fn a_host_where_the_mode_is_not_a_choice_warns_of_nothing() {
        let podman = ScriptedPodman::new().user_mode_networking(Ok(None));
        assert_eq!(check(&podman).await, None);
    }

    #[tokio::test]
    async fn a_machine_that_cannot_be_inspected_warns_of_nothing() {
        let podman = ScriptedPodman::new().user_mode_networking(Err(command_failed(
            "machine inspect podman-machine-default",
            "podman-machine-default: VM does not exist",
        )));
        assert_eq!(check(&podman).await, None);
    }
}
