//! Engine detection: is the Container mode available on this machine?
//!
//! The Engine is a system dependency Fadogen never installs, downloads or
//! elevates privileges for. Detection goes through the Podman boundary only
//! (`podman --version`, `wsl --status` on the platform whose Machine is a
//! WSL distribution, the systemd of the user on the platform that runs the
//! Engine itself) and the rest is pure: the platform gate, macOS on Apple
//! silicon and Linux, a WSL that can run the Machine, a systemd that turns a
//! Quadlet file into a service, and the version floor, Podman 5.4 as on the
//! servers (ADR 0004). The floor is read on the client alone: under WSL the
//! client 5.4.2 brings a Machine whose engine is 5.6.1, and the engine of
//! the Machine is never asked.

use std::path::Path;

use serde::Serialize;

use crate::domain::services::error::{Result, ServiceError};
use crate::domain::units::catalog::{FADOGEN_NETWORK_UNIT, PodHost};
use crate::domain::units::model::{ContainerUser, MountRelabel, PathNaming, PodNetwork};
use crate::infra::podman::{Channel, PodmanPort, UserSystemd, WslStatus};

/// Oldest Podman the Container mode accepts on the developer machine.
pub const MINIMUM_PODMAN_VERSION: (u64, u64) = (5, 4);

/// The host platform, as seen by the detection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Platform {
    pub os: &'static str,
    pub arch: &'static str,
}

impl Platform {
    pub const MACOS_ARM64: Self = Self {
        os: "macos",
        arch: "aarch64",
    };

    /// The platform this binary runs on.
    pub fn current() -> Self {
        Self {
            os: std::env::consts::OS,
            arch: std::env::consts::ARCH,
        }
    }

    /// macOS on Apple silicon, Linux and Windows on x86_64 run the Container
    /// mode. Linux takes no list of distributions nor an architecture guard,
    /// and Windows no list of versions: the version floor, the WSL probe and
    /// the write probe guard a host no bench measured (ADR 0025). Windows on
    /// Arm64 stays closed: its Machine needs nested virtualization, which no
    /// hosted runner offers, so no bench can qualify it.
    pub fn supports_container_mode(self) -> bool {
        self == Self::MACOS_ARM64
            || self.os == "linux"
            || (self.os == "windows" && self.arch == "x86_64")
    }

    /// Whether the Machine of this platform is a WSL distribution, which
    /// the detection then probes. A value and not a `cfg`, so the tests of
    /// any host see both answers. Independent of
    /// [`Self::supports_container_mode`], like [`Self::podman_channel`].
    /// No version of Windows is guarded: what was measured is written in
    /// `docs/testing/container-mode-windows-wsl-bench.md` and
    /// `docs/testing/container-mode-windows-code-bench.md`.
    pub fn needs_wsl(self) -> bool {
        self.os == "windows"
    }

    /// The channel the Podman port runs its commands over on this platform:
    /// the host itself on Linux, the Machine elsewhere. Independent of
    /// [`Self::supports_container_mode`]: a platform has its channel before
    /// the Container mode opens to it.
    pub fn podman_channel(self) -> Channel {
        Channel::for_os(self.os)
    }

    /// The address a pod reaches the host loopback on, `None` on a platform
    /// with no measured gateway.
    ///
    /// The shared services stay native and the pods join them through this
    /// gateway (ADR 0025). In the macOS Machine, `host.containers.internal`
    /// resolves to gvproxy's host address under libkrun and applehv alike.
    /// On a rootless Linux host that name leads to the external address of
    /// the host, which refuses its loopback services: the pod reaches the
    /// address of its own pasta mapping instead ([`pod_network`]). In the
    /// Windows Machine the name leads nowhere and its value changes with
    /// the Podman version: the pod is handed the address itself, which
    /// reaches the Windows loopback once the Machine runs with user-mode
    /// networking. That constant is per OS and was measured on x86_64 alone.
    ///
    /// On macOS and Linux the host sees every connection arrive from
    /// `127.0.0.1`, so a service bound to loopback only needs no change; on
    /// Windows a service bound to `127.0.0.1` alone answers, and the native
    /// MariaDB sees the pod as `localhost`. Independent of
    /// [`Self::supports_container_mode`], like [`Self::podman_channel`].
    pub fn host_gateway(self) -> Option<&'static str> {
        match self.podman_channel() {
            Channel::Local => Some(PASTA_HOST_GATEWAY),
            Channel::Machine if self == Self::MACOS_ARM64 => Some(MACOS_HOST_GATEWAY),
            Channel::Machine if self.os == "windows" => Some(WINDOWS_HOST_GATEWAY),
            Channel::Machine => None,
        }
    }

    /// How this platform names a tree of the host where the Engine runs.
    ///
    /// The macOS Machine and a Linux host name the tree as the host does,
    /// the path identity of ADR 0014. The Windows Machine loses that
    /// identity: WSL mounts the drives of the host below `/mnt/`. The
    /// choice follows the platform and not its channel, which Windows
    /// shares with macOS. Independent of [`Self::supports_container_mode`],
    /// like [`Self::podman_channel`].
    pub fn path_naming(self) -> PathNaming {
        if self.os == "windows" {
            PathNaming::WslDrives
        } else {
            PathNaming::Identity
        }
    }

    /// The name `path`, a tree of the host, carries where the Engine runs,
    /// or the named refusal of a tree that has none. The write probe reads
    /// it here and the PHP member in its [`PodHost`], both off
    /// [`Self::path_naming`].
    pub fn machine_path(self, path: &Path) -> Result<String> {
        self.path_naming()
            .name(path)
            .map_err(|reason| ServiceError::UntranslatablePath {
                path: path.display().to_string(),
                detail: reason.to_string(),
            })
    }

    /// What a project pod owes to this platform, each fact read from its
    /// single source.
    pub fn pod_host(self) -> PodHost {
        let channel = self.podman_channel();
        PodHost {
            gateway: self.host_gateway(),
            network: pod_network(channel),
            php_user: php_member_user(channel),
            project_relabel: project_mount_relabel(channel),
        }
    }
}

/// The network of a project pod over `channel`.
///
/// Over [`Channel::Local`] the pod carries its own pasta mapping of the host
/// loopback, a value the Quadlet generator hands to `--network` as it is.
/// Podman refuses pasta beside a bridge, so the pod joins no network Unit
/// there, and it shares no segment with any other container (ADR 0025). Over
/// [`Channel::Machine`] the pod joins the shared network Unit, which isolates
/// it from the user's other containers.
pub fn pod_network(channel: Channel) -> PodNetwork {
    match channel {
        Channel::Local => {
            PodNetwork::Verbatim(format!("pasta:--map-host-loopback,{PASTA_HOST_GATEWAY}"))
        }
        Channel::Machine => PodNetwork::Unit(FADOGEN_NETWORK_UNIT.into()),
    }
}

/// The user the PHP member of a project pod runs as over `channel`, `None`
/// for the image default, uid 33. The member Unit and the write probe both
/// read it here, so the probe can never test a user the pod does not run.
///
/// Over [`Channel::Local`] the Engine is rootless on the host: the default
/// user namespace maps the container's root to the host user and every other
/// uid to a sub-uid, so uid 33 cannot write into a project tree the host user
/// owns, while root of the container writes files that user owns (ADR 0014).
/// Over [`Channel::Machine`] the image default writes through the virtiofs
/// mount of the Machine.
pub fn php_member_user(channel: Channel) -> Option<ContainerUser> {
    match channel {
        Channel::Local => Some(ContainerUser::ROOT),
        Channel::Machine => None,
    }
}

/// The SELinux relabel the bind mount of a project tree carries over
/// `channel`, `None` for a mount left unlabeled. The member Unit and the
/// write probe both read it here, so the probe can never test a mount the
/// pod does not make.
///
/// Over [`Channel::Local`] the Engine runs on the host under the host's
/// labels, and under SELinux a container reads nothing of an unlabeled home
/// directory: the mount is relabeled shared, without detecting SELinux,
/// Podman leaving the labels alone on a host that has none (ADR 0014). Over
/// [`Channel::Machine`] the tree arrives through the virtiofs mount of the
/// Machine, which takes no label.
pub fn project_mount_relabel(channel: Channel) -> Option<MountRelabel> {
    match channel {
        Channel::Local => Some(MountRelabel::Shared),
        Channel::Machine => None,
    }
}

/// The gateway address inside the macOS Machine, measured at the bench
/// under both providers (ADR 0025).
const MACOS_HOST_GATEWAY: &str = "host.containers.internal";

/// The address that reaches the Windows loopback from a Machine under
/// user-mode networking, measured at the bench on x86_64 with the Podman
/// clients 5.4.2 and 6.1.2. Written as an address: `host.containers.internal` answers on
/// none of the measured configurations (ADR 0025).
const WINDOWS_HOST_GATEWAY: &str = "192.168.127.254";

/// The address a rootless pod maps the host loopback to with pasta, chosen
/// by Fadogen in the link-local range and measured at the bench on Podman
/// 5.4.2 and 5.8.2 (ADR 0025).
const PASTA_HOST_GATEWAY: &str = "169.254.1.3";

/// Why the Container mode cannot be entered, most fundamental blocker first:
/// an unsupported platform masks everything else, a WSL that cannot run the
/// Machine masks the CLI the user installs after it, a missing CLI masks
/// its version, and Podman masks the systemd its package completes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum ContainerModeBlocker {
    PlatformUnsupported,
    /// WSL is absent or cannot run a WSL 2 distribution; the command that
    /// lifts it is in [`PodmanStatus::wsl_command`].
    WslUnavailable,
    PodmanNotInstalled,
    PodmanTooOld,
    /// The systemd of the user, which starts the pods of a host that runs the
    /// Engine itself, gave no answer; the detail is in
    /// [`PodmanStatus::probe_error`].
    UserSystemdUnavailable,
    /// That systemd would load no service from a Quadlet file: it finds no
    /// generator of Podman's.
    QuadletGeneratorMissing,
    /// `wsl --status` gave no answer to read, which says nothing of WSL;
    /// the detail is in [`PodmanStatus::probe_error`].
    WslProbeFailed,
    /// The boundary failed to answer (timeout, unreadable output); the
    /// detail is in [`PodmanStatus::probe_error`].
    ProbeFailed,
}

/// State of the Engine as shown on the dashboard.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PodmanStatus {
    /// Whether the `podman` CLI was found.
    pub installed: bool,
    /// Client version when installed, e.g. `6.0.2`.
    pub version: Option<String>,
    /// Version floor the Container mode requires, e.g. `5.4`.
    pub minimum_version: String,
    /// Whether this host platform runs the Container mode.
    pub platform_supported: bool,
    /// Detail when the probe itself failed (see [`ContainerModeBlocker::ProbeFailed`]).
    pub probe_error: Option<String>,
    /// The command the user runs when WSL cannot run the Machine, `None`
    /// everywhere else. It asks for administrator rights: Fadogen names it
    /// and never runs it.
    pub wsl_command: Option<String>,
    /// `None` when the Container mode is available.
    pub unavailable_reason: Option<ContainerModeBlocker>,
}

impl PodmanStatus {
    /// The typed error that explains why the Container mode is unavailable,
    /// `Ok(())` when it is available.
    pub fn require_available(&self) -> Result<()> {
        match self.unavailable_reason {
            None => Ok(()),
            Some(ContainerModeBlocker::PlatformUnsupported) => {
                Err(ServiceError::ContainerModeUnsupportedPlatform)
            }
            Some(ContainerModeBlocker::WslUnavailable) => Err(ServiceError::WslUnavailable {
                command: self.wsl_command.clone().unwrap_or_default(),
            }),
            Some(ContainerModeBlocker::PodmanNotInstalled) => Err(ServiceError::PodmanNotInstalled),
            Some(ContainerModeBlocker::PodmanTooOld) => Err(ServiceError::PodmanTooOld {
                version: self.version.clone().unwrap_or_default(),
                minimum: self.minimum_version.clone(),
            }),
            Some(ContainerModeBlocker::UserSystemdUnavailable) => Err(
                ServiceError::UserSystemdUnavailable(self.probe_error.clone().unwrap_or_default()),
            ),
            Some(ContainerModeBlocker::QuadletGeneratorMissing) => {
                Err(ServiceError::QuadletGeneratorMissing)
            }
            Some(ContainerModeBlocker::WslProbeFailed) => Err(ServiceError::WslProbeFailed(
                self.probe_error.clone().unwrap_or_default(),
            )),
            Some(ContainerModeBlocker::ProbeFailed) => Err(ServiceError::PodmanProbeFailed(
                self.probe_error.clone().unwrap_or_default(),
            )),
        }
    }
}

/// Outcome of asking the boundary for the Podman version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Probe {
    /// The CLI answered with its version.
    Found(String),
    /// The CLI is not installed.
    Absent,
    /// The boundary could not get an answer (timeout, unreadable output).
    Failed(String),
}

/// Outcome of asking the boundary for what the Engine needs of the host
/// beside Podman, which each platform has at most one of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostProbe {
    /// The Machine brings everything the Engine needs: nothing was read.
    Machine,
    /// The Machine is a WSL distribution, and this is what WSL says.
    Wsl(WslStatus),
    /// The boundary could not get an answer, which says nothing of WSL.
    WslFailed(String),
    /// The Engine runs on the host, whose systemd starts the pods.
    UserSystemd(UserSystemd),
    /// The systemd of the user gave no answer: it can start no pod either.
    UserSystemdFailed(String),
}

/// Probes the Engine through the boundary and evaluates it for `platform`.
pub async fn detect(podman: &impl PodmanPort, platform: Platform) -> PodmanStatus {
    let probe = match podman.client_version().await {
        Ok(Some(version)) => Probe::Found(version),
        Ok(None) => Probe::Absent,
        Err(e) => {
            log::warn!("[Mode] Podman probe failed: {e}");
            Probe::Failed(e.to_string())
        }
    };
    let host = if platform.needs_wsl() {
        match podman.wsl_status().await {
            Ok(Some(status)) => HostProbe::Wsl(status),
            // A port that reads nothing where the platform needs WSL is
            // miswired, and silence must not read as a WSL that is there.
            Ok(None) => HostProbe::WslFailed("the port did not probe WSL".into()),
            Err(e) => {
                log::warn!("[Mode] WSL probe failed: {e}");
                HostProbe::WslFailed(e.to_string())
            }
        }
    } else if platform.podman_channel() == Channel::Local {
        match podman.user_systemd().await {
            Ok(Some(systemd)) => HostProbe::UserSystemd(systemd),
            // As for WSL, silence must not read as a systemd that is there.
            Ok(None) => HostProbe::UserSystemdFailed("the port did not probe systemd".into()),
            Err(e) => {
                log::warn!("[Mode] The systemd of the user did not answer: {e}");
                HostProbe::UserSystemdFailed(e.to_string())
            }
        }
    } else {
        HostProbe::Machine
    };
    evaluate(platform, &probe, &host)
}

/// Pure evaluation of the probe outcomes for a platform.
pub fn evaluate(platform: Platform, probe: &Probe, host: &HostProbe) -> PodmanStatus {
    let platform_supported = platform.supports_container_mode();
    let unavailable_reason = if platform_supported {
        blocker_behind_the_portal(probe, host)
    } else {
        Some(ContainerModeBlocker::PlatformUnsupported)
    };
    let version = match probe {
        Probe::Found(v) => Some(v.clone()),
        Probe::Absent | Probe::Failed(_) => None,
    };
    PodmanStatus {
        installed: version.is_some(),
        version,
        minimum_version: format!("{}.{}", MINIMUM_PODMAN_VERSION.0, MINIMUM_PODMAN_VERSION.1),
        platform_supported,
        probe_error: match (host, probe) {
            // The detail follows the order of the blockers.
            (HostProbe::WslFailed(detail), _)
            | (_, Probe::Failed(detail))
            | (HostProbe::UserSystemdFailed(detail), _) => Some(detail.clone()),
            _ => None,
        },
        wsl_command: match host {
            HostProbe::Wsl(status) => status.remedy().map(ToString::to_string),
            _ => None,
        },
        unavailable_reason,
    }
}

/// The blocker of a platform the Container mode is open to, `None` when the
/// mode is available. Apart from the portal, which [`evaluate`] applies
/// first and which says nothing of the host nor of Podman.
fn blocker_behind_the_portal(probe: &Probe, host: &HostProbe) -> Option<ContainerModeBlocker> {
    match host {
        HostProbe::Wsl(status) if status.remedy().is_some() => {
            return Some(ContainerModeBlocker::WslUnavailable);
        }
        HostProbe::WslFailed(_) => return Some(ContainerModeBlocker::WslProbeFailed),
        _ => {}
    }
    match probe {
        Probe::Absent => Some(ContainerModeBlocker::PodmanNotInstalled),
        Probe::Failed(_) => Some(ContainerModeBlocker::ProbeFailed),
        Probe::Found(v) if !meets_minimum(v) => Some(ContainerModeBlocker::PodmanTooOld),
        Probe::Found(_) => match host {
            HostProbe::UserSystemdFailed(_) => Some(ContainerModeBlocker::UserSystemdUnavailable),
            HostProbe::UserSystemd(UserSystemd::NoQuadletGenerator) => {
                Some(ContainerModeBlocker::QuadletGeneratorMissing)
            }
            _ => None,
        },
    }
}

/// Whether `version` is at least [`MINIMUM_PODMAN_VERSION`]. An unparsable
/// version is treated as too old rather than silently accepted.
fn meets_minimum(version: &str) -> bool {
    parse_major_minor(version).is_some_and(|v| v >= MINIMUM_PODMAN_VERSION)
}

/// `6.0.2` → `(6, 0)`, `6.1.0-dev` → `(6, 1)`, `7` → `(7, 0)`.
fn parse_major_minor(version: &str) -> Option<(u64, u64)> {
    let numeric: String = version
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    let mut parts = numeric.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().map_or(Some(0), |m| m.parse().ok())?;
    Some((major, minor))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infra::podman::fake::{PodmanCall, ScriptedPodman, command_failed};
    use crate::infra::podman::{CommandOutput, PodmanError};

    const LINUX_X64: Platform = Platform {
        os: "linux",
        arch: "x86_64",
    };
    const LINUX_ARM64: Platform = Platform {
        os: "linux",
        arch: "aarch64",
    };
    const WINDOWS_X64: Platform = Platform {
        os: "windows",
        arch: "x86_64",
    };
    const WINDOWS_ARM64: Platform = Platform {
        os: "windows",
        arch: "aarch64",
    };
    const MACOS_X64: Platform = Platform {
        os: "macos",
        arch: "x86_64",
    };

    #[test]
    fn available_on_macos_arm64_with_podman_6() {
        let status = evaluate(
            Platform::MACOS_ARM64,
            &Probe::Found("6.0.2".into()),
            &HostProbe::Machine,
        );
        assert_eq!(status.unavailable_reason, None);
        assert!(status.installed);
        assert!(status.platform_supported);
        assert_eq!(status.version.as_deref(), Some("6.0.2"));
        assert!(status.require_available().is_ok());
    }

    #[test]
    fn linux_runs_the_container_mode_on_either_architecture() {
        // No list of distributions and no architecture guard: the version
        // floor and the write probe are the guards of an unmeasured host.
        for platform in [LINUX_X64, LINUX_ARM64] {
            assert!(platform.supports_container_mode(), "{platform:?}");
            let status = evaluate(
                platform,
                &Probe::Found("5.4.2".into()),
                &HostProbe::UserSystemd(UserSystemd::Ready),
            );
            assert_eq!(status.unavailable_reason, None, "{platform:?}");
            assert!(status.platform_supported);
            assert!(status.require_available().is_ok());
        }
    }

    #[test]
    fn linux_under_the_floor_is_too_old_rather_than_unsupported() {
        for platform in [LINUX_X64, LINUX_ARM64] {
            let status = evaluate(platform, &Probe::Found("5.3.2".into()), &HostProbe::Machine);
            assert_eq!(
                status.unavailable_reason,
                Some(ContainerModeBlocker::PodmanTooOld),
                "{platform:?}"
            );
            assert!(status.platform_supported);
        }
    }

    #[test]
    fn windows_runs_the_container_mode_on_x86_64() {
        // As on Linux, no list of versions: the version floor, the WSL probe
        // and the write probe are the guards of an unmeasured host.
        assert!(WINDOWS_X64.supports_container_mode());
        let status = evaluate(
            WINDOWS_X64,
            &Probe::Found("6.1.2".into()),
            &HostProbe::Wsl(WslStatus::Ready),
        );
        assert_eq!(status.unavailable_reason, None);
        assert!(status.platform_supported);
        assert!(status.require_available().is_ok());
    }

    #[test]
    fn windows_on_arm64_is_closed_even_with_podman_and_wsl_ready() {
        // No bench can qualify it: the Machine needs nested virtualization,
        // which the hosted Arm64 runner lacks.
        assert!(!WINDOWS_ARM64.supports_container_mode());
        let status = evaluate(
            WINDOWS_ARM64,
            &Probe::Found("6.1.2".into()),
            &HostProbe::Wsl(WslStatus::Ready),
        );
        assert_eq!(
            status.unavailable_reason,
            Some(ContainerModeBlocker::PlatformUnsupported)
        );
        assert!(!status.platform_supported);
        assert!(status.require_available().is_err());
    }

    #[test]
    fn unsupported_platforms_block_even_with_podman_installed() {
        let status = evaluate(
            MACOS_X64,
            &Probe::Found("6.0.2".into()),
            &HostProbe::Machine,
        );
        assert_eq!(
            status.unavailable_reason,
            Some(ContainerModeBlocker::PlatformUnsupported)
        );
        assert!(status.installed);
        assert!(!status.platform_supported);
        assert!(matches!(
            status.require_available(),
            Err(ServiceError::ContainerModeUnsupportedPlatform)
        ));
    }

    #[test]
    fn missing_podman_blocks() {
        let status = evaluate(Platform::MACOS_ARM64, &Probe::Absent, &HostProbe::Machine);
        assert_eq!(
            status.unavailable_reason,
            Some(ContainerModeBlocker::PodmanNotInstalled)
        );
        assert!(!status.installed);
        assert!(status.version.is_none());
        assert!(matches!(
            status.require_available(),
            Err(ServiceError::PodmanNotInstalled)
        ));
    }

    #[test]
    fn podman_5_4_is_the_accepted_floor() {
        let status = evaluate(
            Platform::MACOS_ARM64,
            &Probe::Found("5.4.0".into()),
            &HostProbe::Machine,
        );
        assert_eq!(status.unavailable_reason, None);
        assert_eq!(status.minimum_version, "5.4");
        assert!(status.require_available().is_ok());
    }

    #[test]
    fn podman_older_than_5_4_blocks() {
        for old in ["5.3.2", "5.0.0", "4.9.3", "garbage"] {
            let status = evaluate(
                Platform::MACOS_ARM64,
                &Probe::Found(old.into()),
                &HostProbe::Machine,
            );
            assert_eq!(
                status.unavailable_reason,
                Some(ContainerModeBlocker::PodmanTooOld),
                "{old}"
            );
            assert!(status.installed);
            assert!(matches!(
                status.require_available(),
                Err(ServiceError::PodmanTooOld { version, minimum })
                    if version == old && minimum == "5.4"
            ));
        }
    }

    #[test]
    fn version_floor_accepts_5_4_and_above_including_pre_releases() {
        for ok in [
            "5.4.0",
            "5.4",
            "5.4.2",
            "5.8.4",
            "5.5.0-dev",
            "6",
            "6.0.2",
            "6.2.0-rc1",
            "10.3.1",
        ] {
            assert!(meets_minimum(ok), "{ok}");
        }
        for ko in ["5.3.99", "5.3.0-dev", "5", "0.1", "", "v5.4.0"] {
            assert!(!meets_minimum(ko), "{ko}");
        }
    }

    #[tokio::test]
    async fn detect_probes_the_version_through_the_port() {
        let podman = ScriptedPodman::new().version(Some("6.0.2"));
        let status = detect(&podman, Platform::MACOS_ARM64).await;
        assert_eq!(status.unavailable_reason, None);
        assert_eq!(podman.calls(), vec![PodmanCall::ClientVersion]);
    }

    #[tokio::test]
    async fn detect_reports_absent_cli_as_not_installed() {
        let podman = ScriptedPodman::new().version(None);
        let status = detect(&podman, Platform::MACOS_ARM64).await;
        assert_eq!(
            status.unavailable_reason,
            Some(ContainerModeBlocker::PodmanNotInstalled)
        );
        assert!(status.probe_error.is_none());
    }

    #[tokio::test]
    async fn detect_surfaces_a_failing_probe_without_claiming_podman_is_absent() {
        let podman = ScriptedPodman::new().version_result(Err(command_failed("--version", "boom")));
        let status = detect(&podman, Platform::MACOS_ARM64).await;
        assert_eq!(
            status.unavailable_reason,
            Some(ContainerModeBlocker::ProbeFailed)
        );
        assert!(status.probe_error.as_deref().unwrap().contains("boom"));
        assert!(matches!(
            status.require_available(),
            Err(ServiceError::PodmanProbeFailed(d)) if d.contains("boom")
        ));
    }

    #[tokio::test]
    async fn detect_keeps_platform_as_the_blocker_when_the_probe_fails_elsewhere() {
        let podman = ScriptedPodman::new().version_result(Err(command_failed("--version", "boom")));
        let status = detect(&podman, MACOS_X64).await;
        assert_eq!(
            status.unavailable_reason,
            Some(ContainerModeBlocker::PlatformUnsupported)
        );
        assert!(status.probe_error.is_some());
    }

    #[tokio::test]
    async fn windows_also_probes_wsl_and_the_others_read_nothing_more() {
        let podman = ScriptedPodman::new()
            .version(Some("6.1.2"))
            .wsl_status(Ok(Some(WslStatus::Ready)));
        let status = detect(&podman, WINDOWS_X64).await;
        assert_eq!(
            podman.calls(),
            vec![PodmanCall::ClientVersion, PodmanCall::WslStatus]
        );
        assert_eq!(status.wsl_command, None);

        for platform in [Platform::MACOS_ARM64, MACOS_X64] {
            assert!(!platform.needs_wsl(), "{platform:?}");
            let podman = ScriptedPodman::on(platform.podman_channel()).version(Some("6.1.2"));
            detect(&podman, platform).await;
            assert_eq!(podman.calls(), vec![PodmanCall::ClientVersion]);
        }
    }

    #[tokio::test]
    async fn linux_also_asks_the_systemd_that_starts_the_pods() {
        for platform in [LINUX_X64, LINUX_ARM64] {
            assert!(!platform.needs_wsl(), "{platform:?}");
            let podman = ScriptedPodman::on(platform.podman_channel())
                .version(Some("5.4.2"))
                .user_systemd(Ok(Some(UserSystemd::Ready)));
            let status = detect(&podman, platform).await;
            assert_eq!(status.unavailable_reason, None);
            assert_eq!(
                podman.calls(),
                vec![PodmanCall::ClientVersion, PodmanCall::UserSystemd]
            );
        }
    }

    #[tokio::test]
    async fn a_podman_whose_generator_systemd_does_not_read_refuses_the_mode() {
        // Podman from Homebrew answers its version, and a reload over the
        // files it cannot turn into services succeeds: the project would be
        // in the Container mode without a pod.
        let podman = ScriptedPodman::on(Channel::Local)
            .version(Some("6.0.2"))
            .user_systemd(Ok(Some(UserSystemd::NoQuadletGenerator)));
        let status = detect(&podman, LINUX_X64).await;
        assert_eq!(status.version.as_deref(), Some("6.0.2"));
        assert_eq!(
            status.unavailable_reason,
            Some(ContainerModeBlocker::QuadletGeneratorMissing)
        );
        assert!(matches!(
            status.require_available(),
            Err(ServiceError::QuadletGeneratorMissing)
        ));
    }

    #[tokio::test]
    async fn a_session_without_systemd_refuses_the_mode_with_what_it_answered() {
        for answer in [
            Err(PodmanError::UserSystemdProbe("no bus".into())),
            // A port that asks nothing where the pods need systemd.
            Ok(None),
        ] {
            let podman = ScriptedPodman::on(Channel::Local)
                .version(Some("6.0.2"))
                .user_systemd(answer);
            let status = detect(&podman, LINUX_X64).await;
            assert_eq!(
                status.unavailable_reason,
                Some(ContainerModeBlocker::UserSystemdUnavailable)
            );
            let detail = status.probe_error.clone().expect("the detail shows");
            assert!(matches!(
                status.require_available(),
                Err(ServiceError::UserSystemdUnavailable(d)) if d == detail
            ));
        }
    }

    #[test]
    fn what_is_wrong_with_podman_masks_the_systemd_its_package_completes() {
        for host in [
            HostProbe::UserSystemd(UserSystemd::NoQuadletGenerator),
            HostProbe::UserSystemdFailed("no bus".into()),
        ] {
            for (probe, blocker) in [
                (Probe::Absent, ContainerModeBlocker::PodmanNotInstalled),
                (
                    Probe::Found("5.3.2".into()),
                    ContainerModeBlocker::PodmanTooOld,
                ),
                (
                    Probe::Failed("boom".into()),
                    ContainerModeBlocker::ProbeFailed,
                ),
            ] {
                let status = evaluate(LINUX_X64, &probe, &host);
                assert_eq!(status.unavailable_reason, Some(blocker));
                if blocker == ContainerModeBlocker::ProbeFailed {
                    assert_eq!(status.probe_error.as_deref(), Some("boom"));
                }
            }
        }
    }

    #[tokio::test]
    async fn the_floor_is_read_on_the_client_and_never_on_the_engine_of_the_machine() {
        // Run 2 of the Windows bench: the client 5.4.2 brings a Machine
        // whose engine is 5.6.1. The fake holds that engine's answer, and
        // the detection never asks for it.
        let podman = ScriptedPodman::new()
            .version(Some("5.4.2"))
            .wsl_status(Ok(Some(WslStatus::Ready)))
            .ssh_output(CommandOutput {
                code: Some(0),
                stdout: "5.6.1\n".into(),
                stderr: String::new(),
            });
        let status = detect(&podman, WINDOWS_X64).await;
        assert_eq!(status.version.as_deref(), Some("5.4.2"));
        assert_eq!(
            blocker_behind_the_portal(
                &Probe::Found("5.4.2".into()),
                &HostProbe::Wsl(WslStatus::Ready)
            ),
            None
        );
        assert!(
            !podman
                .calls()
                .iter()
                .any(|call| matches!(call, PodmanCall::Ssh { .. })),
            "the engine of the Machine was asked: {:?}",
            podman.calls()
        );
    }

    #[test]
    fn a_client_under_the_floor_is_refused_whatever_its_machine_runs() {
        assert_eq!(
            blocker_behind_the_portal(
                &Probe::Found("5.3.2".into()),
                &HostProbe::Wsl(WslStatus::Ready)
            ),
            Some(ContainerModeBlocker::PodmanTooOld)
        );
    }

    #[test]
    fn a_wsl_that_cannot_run_the_machine_is_its_own_blocker() {
        for wsl in [
            WslStatus::NotInstalled,
            WslStatus::KernelMissing,
            WslStatus::VirtualMachinePlatformDisabled,
        ] {
            // Distinct from a missing Podman, and ahead of it: WSL is what
            // the user installs first.
            for probe in [Probe::Found("6.1.2".into()), Probe::Absent] {
                assert_eq!(
                    blocker_behind_the_portal(&probe, &HostProbe::Wsl(wsl)),
                    Some(ContainerModeBlocker::WslUnavailable),
                    "{wsl:?} {probe:?}"
                );
            }
        }
        assert_eq!(
            blocker_behind_the_portal(&Probe::Absent, &HostProbe::Wsl(WslStatus::Ready)),
            Some(ContainerModeBlocker::PodmanNotInstalled)
        );
    }

    #[test]
    fn the_status_names_the_command_the_user_runs() {
        for (wsl, command) in [
            (WslStatus::NotInstalled, "wsl --install --no-distribution"),
            (WslStatus::KernelMissing, "wsl --update"),
            (
                WslStatus::VirtualMachinePlatformDisabled,
                "wsl --install --no-distribution",
            ),
        ] {
            let status = evaluate(
                WINDOWS_X64,
                &Probe::Found("6.1.2".into()),
                &HostProbe::Wsl(wsl),
            );
            assert_eq!(status.wsl_command.as_deref(), Some(command), "{wsl:?}");
            // The version of the client still shows beside the blocker.
            assert_eq!(status.version.as_deref(), Some("6.1.2"));
        }
    }

    #[test]
    fn an_unavailable_wsl_refuses_the_mode_with_its_command() {
        let status = evaluate(
            WINDOWS_X64,
            &Probe::Found("6.1.2".into()),
            &HostProbe::Wsl(WslStatus::KernelMissing),
        );
        assert_eq!(
            status.unavailable_reason,
            Some(ContainerModeBlocker::WslUnavailable)
        );
        assert!(matches!(
            status.require_available(),
            Err(ServiceError::WslUnavailable { command }) if command == "wsl --update"
        ));
    }

    #[tokio::test]
    async fn a_wsl_probe_that_fails_is_a_failed_probe_and_not_a_missing_wsl() {
        let podman = ScriptedPodman::new()
            .version(Some("6.1.2"))
            .wsl_status(Err(PodmanError::WslProbe("timed out".into())));
        let status = detect(&podman, WINDOWS_X64).await;
        assert_eq!(status.wsl_command, None);
        assert!(status.probe_error.as_deref().unwrap().contains("timed out"));
        assert_eq!(
            blocker_behind_the_portal(
                &Probe::Found("6.1.2".into()),
                &HostProbe::WslFailed("timed out".into())
            ),
            Some(ContainerModeBlocker::WslProbeFailed)
        );
    }

    #[test]
    fn a_wsl_probe_that_fails_refuses_the_mode_by_naming_wsl_and_not_podman() {
        let status = evaluate(
            WINDOWS_X64,
            &Probe::Found("6.1.2".into()),
            &HostProbe::WslFailed("timed out".into()),
        );
        assert_eq!(
            status.unavailable_reason,
            Some(ContainerModeBlocker::WslProbeFailed)
        );
        assert!(matches!(
            status.require_available(),
            Err(ServiceError::WslProbeFailed(d)) if d == "timed out"
        ));
    }

    #[tokio::test]
    async fn a_port_that_reads_no_wsl_where_the_platform_needs_it_is_a_failed_probe() {
        let podman = ScriptedPodman::new()
            .version(Some("6.1.2"))
            .wsl_status(Ok(None));
        let status = detect(&podman, WINDOWS_X64).await;
        assert!(status.probe_error.is_some());
    }

    #[test]
    fn windows_names_what_its_wsl_lacks_rather_than_its_platform() {
        let status = evaluate(
            WINDOWS_X64,
            &Probe::Found("6.1.2".into()),
            &HostProbe::Wsl(WslStatus::NotInstalled),
        );
        assert_eq!(
            status.unavailable_reason,
            Some(ContainerModeBlocker::WslUnavailable)
        );
        assert!(status.platform_supported);
    }

    #[test]
    fn linux_takes_the_local_channel_and_the_others_the_machine() {
        assert_eq!(LINUX_X64.podman_channel(), Channel::Local);
        assert_eq!(LINUX_ARM64.podman_channel(), Channel::Local);
        assert_eq!(Platform::MACOS_ARM64.podman_channel(), Channel::Machine);
        assert_eq!(MACOS_X64.podman_channel(), Channel::Machine);
    }

    #[test]
    fn the_php_member_is_root_of_the_container_on_the_local_channel_alone() {
        // Rootless on the host, only root of the container maps to the user
        // who owns the project tree. The Machine keeps the image default,
        // uid 33, proven on its virtiofs mount (ADR 0014).
        assert_eq!(php_member_user(Channel::Local), Some(ContainerUser::ROOT));
        assert_eq!(ContainerUser::ROOT.to_string(), "0:0");
        assert_eq!(php_member_user(Channel::Machine), None);
    }

    #[test]
    fn the_project_mount_is_relabeled_shared_on_the_local_channel_alone() {
        // On the host the Engine lives under SELinux where there is one,
        // and the shared label is the one several containers can hold at
        // once. The virtiofs mount of the Machine takes no label (ADR 0014).
        assert_eq!(
            project_mount_relabel(Channel::Local),
            Some(MountRelabel::Shared)
        );
        assert_eq!(MountRelabel::Shared.to_string(), "z");
        assert_eq!(project_mount_relabel(Channel::Machine), None);
    }

    #[test]
    fn the_host_gateway_is_a_constant_per_os() {
        // ADR 0025: the gateway is a per-OS constant the app injects. The
        // macOS Machine resolves its name under libkrun and applehv alike,
        // a rootless Linux pod reaches the address of its own pasta mapping,
        // and the Windows Machine takes the address itself, the name leading
        // nowhere there. The Windows constant is per OS: only x86_64 was
        // measured.
        assert_eq!(
            Platform::MACOS_ARM64.host_gateway(),
            Some("host.containers.internal")
        );
        for platform in [LINUX_X64, LINUX_ARM64] {
            assert_eq!(platform.host_gateway(), Some("169.254.1.3"), "{platform:?}");
        }
        for platform in [WINDOWS_X64, WINDOWS_ARM64] {
            assert_eq!(
                platform.host_gateway(),
                Some("192.168.127.254"),
                "{platform:?}"
            );
        }
        assert_eq!(MACOS_X64.host_gateway(), None);
    }

    #[test]
    fn a_windows_pod_keeps_the_machine_facts_of_macos_but_for_the_gateway_and_the_naming() {
        // Windows runs the Machine: the pod joins the shared network Unit and
        // carries no pasta mapping, the member keeps the image user and an
        // unlabeled mount. The gateway is its own (ADR 0025), and so is the
        // name of the project tree, WSL mounting the drives below `/mnt/`
        // (ADR 0014).
        assert_eq!(WINDOWS_X64.path_naming(), PathNaming::WslDrives);
        assert_eq!(
            WINDOWS_X64.pod_host(),
            PodHost {
                gateway: Some("192.168.127.254"),
                ..Platform::MACOS_ARM64.pod_host()
            }
        );
        assert_eq!(
            WINDOWS_X64.pod_host().network,
            PodNetwork::Unit("fadogen".into())
        );
    }

    #[test]
    fn the_pod_carries_its_own_pasta_mapping_on_the_local_channel_alone() {
        // Podman refuses pasta beside a bridge: over the local channel the
        // pod maps the host loopback itself and joins no network Unit, in
        // the Machine it joins the shared one (ADR 0025).
        assert_eq!(
            pod_network(Channel::Local),
            PodNetwork::Verbatim("pasta:--map-host-loopback,169.254.1.3".into())
        );
        assert_eq!(
            pod_network(Channel::Machine),
            PodNetwork::Unit("fadogen".into())
        );
    }

    #[test]
    fn the_pasta_mapping_and_the_linux_gateway_name_one_address() {
        // The member is handed the address the pod maps, never another.
        let PodNetwork::Verbatim(mapping) = pod_network(Channel::Local) else {
            panic!("the local channel maps the host loopback itself");
        };
        let gateway = LINUX_X64.host_gateway().expect("Linux has a gateway");
        assert_eq!(mapping.rsplit(',').next(), Some(gateway));
    }

    #[test]
    fn the_platform_decides_whether_a_path_is_translated() {
        // Off Windows the Machine and the Linux host name the tree as the
        // host does (ADR 0014), so the path goes through untouched. The
        // choice follows the platform value: Windows and macOS share their
        // channel.
        let unix = Path::new("/Users/dev/My Projects/app");
        for platform in [Platform::MACOS_ARM64, MACOS_X64, LINUX_X64, LINUX_ARM64] {
            assert_eq!(
                platform.machine_path(unix).expect("passes unchanged"),
                "/Users/dev/My Projects/app",
                "{platform:?}"
            );
        }
        for platform in [WINDOWS_X64, WINDOWS_ARM64] {
            assert_eq!(
                platform
                    .machine_path(Path::new(r"D:\a\projet"))
                    .expect("translates"),
                "/mnt/d/a/projet",
                "{platform:?}"
            );
            let refused = platform.machine_path(unix).expect_err("no drive letter");
            assert!(
                matches!(
                    &refused,
                    ServiceError::UntranslatablePath { path, .. }
                        if path == "/Users/dev/My Projects/app"
                ),
                "{platform:?}: {refused:?}"
            );
        }
    }
}
