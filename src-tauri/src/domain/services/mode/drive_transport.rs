//! The transport the Windows drives reach a WSL Machine over.
//!
//! Under Windows the tree of a project stays on its Windows drive and the
//! PHP member mounts it at the path the Machine names it (ADR 0014,
//! amendment of 2026-12-08). WSL serves the drives over 9p by default, at a
//! price every page and every PHP command of a pod pays: measured on the
//! placement bench of #225, a page of a fresh Laravel took 2.3 s over 9p
//! and 0.59 s over virtiofs, `php artisan --version` 5.9 s and 1.26 s.
//! virtiofs is a setting of the user's `.wslconfig` that Microsoft calls
//! experimental and that holds for every WSL distribution of the user from
//! the `wsl --shutdown` that stops them all. The app reads the transport
//! and a 9p one becomes a [`HostWarning`] of the mode status. It never
//! writes the setting nor shuts WSL down, for the reason the amendment of
//! ADR 0025 at the implementation of #226 gives for the networking mode.

use crate::domain::services::mode::Platform;
use crate::domain::services::mode::model::HostWarning;
use crate::infra::podman::PodmanPort;

/// The mount read: the system drive, which every Windows has. The setting
/// holds for every drive, so one mount tells.
const DRIVE_MOUNT: &str = "/mnt/c";

/// What `findmnt` names the default transport of WSL.
const NINE_P: &str = "9p";

/// Where the setting lives, as Windows names it.
const WSLCONFIG: &str = "%USERPROFILE%\\.wslconfig";

/// The setting that serves the drives over virtiofs, under its section.
const VIRTIOFS_SETTING: &str = "[wsl2]\nvirtiofs=true";

/// What applies the setting, left to the user: the shutdown stops every
/// WSL distribution of theirs, the Machine included, which then starts
/// again on the new transport.
const APPLY_COMMAND: &str = "wsl --shutdown\npodman machine start";

/// Reads the transport of the drives in a WSL Machine, which must be
/// running, and returns the warning the mode status carries when it is 9p.
/// Nothing is ever written, and nothing is run on a platform whose Machine
/// is not a WSL distribution.
///
/// A read that fails or prints nothing says nothing about the transport and
/// warns of nothing, which is logged. Any other type than 9p warns of
/// nothing either: virtiofs is the one that lifts the warning, and a type
/// no bench met is not known to be slow.
pub async fn check(podman: &impl PodmanPort, platform: Platform) -> Option<HostWarning> {
    if !platform.needs_wsl() {
        return None;
    }
    let output = match podman
        .ssh(
            &["findmnt", "--noheadings", "--output", "FSTYPE", DRIVE_MOUNT],
            None,
        )
        .await
    {
        Ok(output) if output.success() => output,
        Ok(output) => {
            log::warn!(
                "[Machine] The transport of the Windows drives is left unread: findmnt {DRIVE_MOUNT} exited with {:?}: {}",
                output.code,
                output.stderr.trim()
            );
            return None;
        }
        Err(e) => {
            log::warn!("[Machine] The transport of the Windows drives is left unread: {e}");
            return None;
        }
    };
    match output.stdout.split_whitespace().next() {
        Some(NINE_P) => {
            log::warn!(
                "[Machine] The Windows drives reach the Machine over 9p, every pod reads its project slowly"
            );
            Some(HostWarning::DrivesOver9p {
                file: WSLCONFIG.into(),
                setting: VIRTIOFS_SETTING.into(),
                command: APPLY_COMMAND.into(),
            })
        }
        Some(_) => None,
        None => {
            log::warn!(
                "[Machine] The transport of the Windows drives is left unread: findmnt {DRIVE_MOUNT} printed nothing"
            );
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infra::podman::CommandOutput;
    use crate::infra::podman::fake::{PodmanCall, ScriptedPodman, command_failed};

    const WINDOWS: Platform = Platform {
        os: "windows",
        arch: "x86_64",
    };

    fn findmnt() -> PodmanCall {
        PodmanCall::ssh(&["findmnt", "--noheadings", "--output", "FSTYPE", "/mnt/c"])
    }

    fn printed(stdout: &str) -> CommandOutput {
        CommandOutput {
            code: Some(0),
            stdout: stdout.into(),
            stderr: String::new(),
        }
    }

    #[tokio::test]
    async fn drives_over_9p_warn_with_the_setting_and_the_gestures_left_to_the_user() {
        // The type `findmnt` reported of `/mnt/c` in the Machine of the
        // placement bench of #225, run 2, before the setting.
        let podman = ScriptedPodman::new().ssh_output(printed("9p\n"));

        let warning = check(&podman, WINDOWS).await;

        assert_eq!(
            warning,
            Some(HostWarning::DrivesOver9p {
                file: "%USERPROFILE%\\.wslconfig".into(),
                setting: "[wsl2]\nvirtiofs=true".into(),
                command: "wsl --shutdown\npodman machine start".into(),
            })
        );
        // Read only: neither the setting is written nor WSL shut down.
        assert_eq!(podman.calls(), vec![findmnt()]);
    }

    #[tokio::test]
    async fn drives_over_virtiofs_warn_of_nothing() {
        // The type it reported once the setting held, same run.
        let podman = ScriptedPodman::new().ssh_output(printed("virtiofs\n"));
        assert_eq!(check(&podman, WINDOWS).await, None);
        assert_eq!(podman.calls(), vec![findmnt()]);
    }

    #[tokio::test]
    async fn a_transport_no_bench_met_warns_of_nothing() {
        let podman = ScriptedPodman::new().ssh_output(printed("drvfs\n"));
        assert_eq!(check(&podman, WINDOWS).await, None);
    }

    #[tokio::test]
    async fn a_read_that_fails_warns_of_nothing() {
        // No such mount: `findmnt` prints nothing and exits 1.
        let podman = ScriptedPodman::new().ssh_output(CommandOutput {
            code: Some(1),
            stdout: String::new(),
            stderr: String::new(),
        });
        assert_eq!(check(&podman, WINDOWS).await, None);

        let podman = ScriptedPodman::new().ssh_output(printed(""));
        assert_eq!(check(&podman, WINDOWS).await, None);

        let podman = ScriptedPodman::new().ssh_result(Err(command_failed(
            "machine ssh podman-machine-default",
            "podman-machine-default: VM does not exist",
        )));
        assert_eq!(check(&podman, WINDOWS).await, None);
    }

    #[tokio::test]
    async fn a_platform_whose_machine_is_not_wsl_reads_nothing() {
        for platform in [
            Platform::MACOS_ARM64,
            Platform {
                os: "linux",
                arch: "x86_64",
            },
        ] {
            let podman = ScriptedPodman::new();
            assert_eq!(check(&podman, platform).await, None, "{platform:?}");
            assert!(podman.calls().is_empty(), "{platform:?}");
        }
    }
}
