//! Engine detection: is the Container mode available on this machine?
//!
//! The Engine is a system dependency Fadogen never installs, downloads or
//! elevates privileges for. Detection goes through the Podman boundary only
//! (`podman --version`) and the rest is pure: the platform gate, macOS on
//! Apple silicon and Linux, and the version floor, Podman 5.4 as on the
//! servers (ADR 0004).

use std::path::Path;

use serde::Serialize;

use crate::domain::services::error::{Result, ServiceError};
use crate::domain::units::catalog::{FADOGEN_NETWORK_UNIT, PodHost};
use crate::domain::units::model::{ContainerUser, MountRelabel, PodNetwork};
use crate::infra::podman::{Channel, PodmanPort};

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

    /// macOS on Apple silicon and Linux run the Container mode. Linux takes
    /// neither a list of distributions nor an architecture guard: the
    /// version floor and the write probe guard a host no bench measured
    /// (ADR 0025).
    pub fn supports_container_mode(self) -> bool {
        self == Self::MACOS_ARM64 || self.os == "linux"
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
    /// Windows a service bound to `127.0.0.1` alone answers, and the peer
    /// address it sees is not measured. Independent of
    /// [`Self::supports_container_mode`], like [`Self::podman_channel`].
    pub fn host_gateway(self) -> Option<&'static str> {
        match self.podman_channel() {
            Channel::Local => Some(PASTA_HOST_GATEWAY),
            Channel::Machine if self == Self::MACOS_ARM64 => Some(MACOS_HOST_GATEWAY),
            Channel::Machine if self.os == "windows" => Some(WINDOWS_HOST_GATEWAY),
            Channel::Machine => None,
        }
    }

    /// The name `path`, a tree of the host, carries where the Engine runs.
    /// The PHP member mounts the project under it and the write probe
    /// writes through it, both reading it here.
    ///
    /// The macOS Machine and a Linux host name the tree as the host does,
    /// the path identity of ADR 0014, so the path passes unchanged. The
    /// Windows Machine loses that identity ([`windows_machine_path`]). The
    /// choice follows the platform and not its channel, which Windows
    /// shares with macOS.
    pub fn machine_path(self, path: &Path) -> Result<String> {
        if self.os != "windows" {
            return Ok(path.display().to_string());
        }
        path.to_str()
            .ok_or(Untranslatable::NotUnicode)
            .and_then(windows_machine_path)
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

/// The name a Windows path carries inside the Machine: WSL mounts every
/// drive below `/mnt/` under its lowercased letter, so `D:\a\projet` is
/// `/mnt/d/a/projet`. Measured at the bench on `D:` alone, with neither a
/// space nor a non-ASCII character (ADR 0014).
///
/// Works on the text of the path: `std::path` knows neither a drive letter
/// nor a backslash off Windows, where the tests run. Both separators are
/// taken, Windows accepting them mixed. A path the rule cannot name is
/// refused by its reason rather than handed over as a wrong name.
pub fn windows_machine_path(path: &str) -> std::result::Result<String, Untranslatable> {
    let path = path.replace('\\', "/");
    if path.starts_with("//?/") || path.starts_with("//./") {
        return Err(Untranslatable::Verbatim);
    }
    if path.starts_with("//") {
        return Err(Untranslatable::Unc);
    }
    let mut chars = path.chars();
    let (Some(drive), Some(':'), Some('/')) = (chars.next(), chars.next(), chars.next()) else {
        return Err(Untranslatable::Relative);
    };
    if !drive.is_ascii_alphabetic() {
        return Err(Untranslatable::Relative);
    }
    let mut machine = format!("/mnt/{}", drive.to_ascii_lowercase());
    for component in chars.as_str().split('/').filter(|part| !part.is_empty()) {
        machine.push('/');
        machine.push_str(component);
    }
    Ok(machine)
}

/// Why a Windows path has no name inside the Machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Untranslatable {
    /// `\\server\share`: a network share is no drive of the Machine.
    Unc,
    /// `\\?\` or `\\.\`: a verbatim or device path.
    Verbatim,
    /// Anything that does not start at the root of a drive letter.
    Relative,
    /// A path that is not Unicode, which no text rule can rewrite.
    NotUnicode,
}

impl std::fmt::Display for Untranslatable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Unc => "a network share is not mounted inside the Machine",
            Self::Verbatim => "a verbatim or device path is not supported",
            Self::Relative => "the path does not start at the root of a drive letter",
            Self::NotUnicode => "the path is not valid Unicode",
        })
    }
}

/// Why the Container mode cannot be entered, most fundamental blocker first:
/// an unsupported platform masks everything else, a missing CLI masks its
/// version.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum ContainerModeBlocker {
    PlatformUnsupported,
    PodmanNotInstalled,
    PodmanTooOld,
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
            Some(ContainerModeBlocker::PodmanNotInstalled) => Err(ServiceError::PodmanNotInstalled),
            Some(ContainerModeBlocker::PodmanTooOld) => Err(ServiceError::PodmanTooOld {
                version: self.version.clone().unwrap_or_default(),
                minimum: self.minimum_version.clone(),
            }),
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
    evaluate(platform, &probe)
}

/// Pure evaluation of a probe outcome for a platform.
pub fn evaluate(platform: Platform, probe: &Probe) -> PodmanStatus {
    let platform_supported = platform.supports_container_mode();
    let unavailable_reason = if !platform_supported {
        Some(ContainerModeBlocker::PlatformUnsupported)
    } else {
        match probe {
            Probe::Absent => Some(ContainerModeBlocker::PodmanNotInstalled),
            Probe::Failed(_) => Some(ContainerModeBlocker::ProbeFailed),
            Probe::Found(v) if meets_minimum(v) => None,
            Probe::Found(_) => Some(ContainerModeBlocker::PodmanTooOld),
        }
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
        probe_error: match probe {
            Probe::Failed(detail) => Some(detail.clone()),
            Probe::Found(_) | Probe::Absent => None,
        },
        unavailable_reason,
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
        let status = evaluate(Platform::MACOS_ARM64, &Probe::Found("6.0.2".into()));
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
            let status = evaluate(platform, &Probe::Found("5.4.2".into()));
            assert_eq!(status.unavailable_reason, None, "{platform:?}");
            assert!(status.platform_supported);
            assert!(status.require_available().is_ok());
        }
    }

    #[test]
    fn linux_under_the_floor_is_too_old_rather_than_unsupported() {
        for platform in [LINUX_X64, LINUX_ARM64] {
            let status = evaluate(platform, &Probe::Found("5.3.2".into()));
            assert_eq!(
                status.unavailable_reason,
                Some(ContainerModeBlocker::PodmanTooOld),
                "{platform:?}"
            );
            assert!(status.platform_supported);
        }
    }

    #[test]
    fn unsupported_platforms_block_even_with_podman_installed() {
        for platform in [WINDOWS_X64, MACOS_X64] {
            let status = evaluate(platform, &Probe::Found("6.0.2".into()));
            assert_eq!(
                status.unavailable_reason,
                Some(ContainerModeBlocker::PlatformUnsupported),
                "{platform:?}"
            );
            assert!(status.installed);
            assert!(!status.platform_supported);
            assert!(matches!(
                status.require_available(),
                Err(ServiceError::ContainerModeUnsupportedPlatform)
            ));
        }
    }

    #[test]
    fn missing_podman_blocks() {
        let status = evaluate(Platform::MACOS_ARM64, &Probe::Absent);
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
        let status = evaluate(Platform::MACOS_ARM64, &Probe::Found("5.4.0".into()));
        assert_eq!(status.unavailable_reason, None);
        assert_eq!(status.minimum_version, "5.4");
        assert!(status.require_available().is_ok());
    }

    #[test]
    fn podman_older_than_5_4_blocks() {
        for old in ["5.3.2", "5.0.0", "4.9.3", "garbage"] {
            let status = evaluate(Platform::MACOS_ARM64, &Probe::Found(old.into()));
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
        let status = detect(&podman, WINDOWS_X64).await;
        assert_eq!(
            status.unavailable_reason,
            Some(ContainerModeBlocker::PlatformUnsupported)
        );
        assert!(status.probe_error.is_some());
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
    fn windows_has_its_gateway_before_the_container_mode_opens_to_it() {
        // The gateway is apart from the portal: the code hands out the
        // measured address while the Container mode stays closed to Windows.
        assert!(!WINDOWS_X64.supports_container_mode());
        assert!(WINDOWS_X64.host_gateway().is_some());
    }

    #[test]
    fn a_windows_pod_keeps_the_machine_facts_of_macos_but_for_the_gateway() {
        // Windows runs the Machine: the pod joins the shared network Unit and
        // carries no pasta mapping, the member keeps the image user and an
        // unlabeled mount. Only the gateway is its own (ADR 0025).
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
    fn a_windows_path_is_named_under_mnt_with_its_drive_lowercased() {
        // Measured at the bench on `D:` alone: `D:\a\projet` is
        // `/mnt/d/a/projet` inside the Machine. Every other row follows the
        // same rule without a measure of its own.
        for (host, machine) in [
            (r"D:\a\projet", "/mnt/d/a/projet"),
            (r"C:\Users\dev\projet", "/mnt/c/Users/dev/projet"),
            (r"c:\Users\dev\projet", "/mnt/c/Users/dev/projet"),
            (r"d:\a\projet", "/mnt/d/a/projet"),
            (r"C:\Users\dev\My Projects\app", "/mnt/c/Users/dev/My Projects/app"),
            (r"C:\Users\Zoé\café\проект", "/mnt/c/Users/Zoé/café/проект"),
            ("C:/Users/dev/projet", "/mnt/c/Users/dev/projet"),
            (r"C:\Users/dev\projet/public", "/mnt/c/Users/dev/projet/public"),
            (r"D:\a\projet\", "/mnt/d/a/projet"),
            (r"D:\", "/mnt/d"),
        ] {
            assert_eq!(windows_machine_path(host).as_deref(), Ok(machine), "{host}");
        }
    }

    #[test]
    fn a_windows_path_with_no_name_in_the_machine_is_refused_by_its_reason() {
        for (host, reason) in [
            (r"\\server\share\projet", Untranslatable::Unc),
            ("//server/share/projet", Untranslatable::Unc),
            (r"\\wsl.localhost\Ubuntu\home\dev", Untranslatable::Unc),
            (r"\\?\C:\Users\dev\projet", Untranslatable::Verbatim),
            (r"\\?\UNC\server\share", Untranslatable::Verbatim),
            (r"\\.\C:\Users\dev", Untranslatable::Verbatim),
            (r"projet\public", Untranslatable::Relative),
            (r".\projet", Untranslatable::Relative),
            (r"C:projet", Untranslatable::Relative),
            (r"\Users\dev\projet", Untranslatable::Relative),
            ("/Users/dev/projet", Untranslatable::Relative),
            (r"1:\projet", Untranslatable::Relative),
            ("", Untranslatable::Relative),
        ] {
            assert_eq!(windows_machine_path(host), Err(reason), "{host}");
        }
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
