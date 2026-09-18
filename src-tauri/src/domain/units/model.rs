//! Unit model: the container, pod, network and volume definitions Fadogen
//! renders as Quadlet files.
//!
//! The model is deliberately restricted to the subset of Quadlet that Podman
//! 5.4 understands (ADR 0004), the floor the local Machine and the servers
//! share, so the same definitions serve both. Every field is plain data: this
//! module performs no I/O and never talks to Podman or systemd.

use std::net::IpAddr;
use std::path::PathBuf;

/// A container image pinned to an explicit tag.
///
/// Pinning by tag is mandatory: a floating reference would make the rendered
/// Unit depend on what the registry serves the day it is pulled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinnedImage {
    /// Fully qualified repository, e.g. `docker.io/serversideup/php`.
    pub repository: String,
    /// Tag, e.g. `v1.2.3`.
    pub tag: String,
}

impl PinnedImage {
    pub fn new(repository: impl Into<String>, tag: impl Into<String>) -> Self {
        Self {
            repository: repository.into(),
            tag: tag.into(),
        }
    }

    /// The image reference as Podman expects it (`repository:tag`).
    pub fn reference(&self) -> String {
        format!("{}:{}", self.repository, self.tag)
    }
}

/// A container port published on the host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishedPort {
    /// Host interface to bind. `None` binds every IPv4 address of the host.
    pub host_ip: Option<IpAddr>,
    pub host_port: u16,
    pub container_port: u16,
}

impl PublishedPort {
    /// Publishes on the host loopback only, host port first, mirroring
    /// Podman's `host:container` publish syntax.
    pub fn loopback_to(host_port: u16, container_port: u16) -> Self {
        Self {
            host_ip: Some(IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)),
            host_port,
            container_port,
        }
    }
}

/// Where the data mounted into a container comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VolumeSource {
    /// An absolute directory or file on the host running Podman.
    HostPath(PathBuf),
    /// A named volume declared by a [`VolumeUnit`] of the same batch, by Unit
    /// name (without the `.volume` extension).
    Unit(String),
}

/// A mount inside a container.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VolumeMount {
    pub source: VolumeSource,
    /// Absolute path inside the container.
    pub target: String,
    pub read_only: bool,
    /// SELinux relabel of the source, `None` to leave its labels alone.
    pub relabel: Option<MountRelabel>,
}

/// The SELinux relabel Podman applies to the source of a mount before the
/// container starts. Displays as the mount option Podman reads.
///
/// Shared is the only variant. The private label, Podman's `Z`, reserves the
/// tree to the last container that mounted it, while several gestures mount
/// the same project tree (ADR 0014): it has no spelling here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MountRelabel {
    /// Podman's `z`: a label every container can read and write.
    Shared,
}

impl std::fmt::Display for MountRelabel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Shared => f.write_str("z"),
        }
    }
}

impl VolumeMount {
    pub fn host_path(source: impl Into<PathBuf>, target: impl Into<String>) -> Self {
        Self {
            source: VolumeSource::HostPath(source.into()),
            target: target.into(),
            read_only: false,
            relabel: None,
        }
    }

    pub fn unit(unit_name: impl Into<String>, target: impl Into<String>) -> Self {
        Self {
            source: VolumeSource::Unit(unit_name.into()),
            target: target.into(),
            read_only: false,
            relabel: None,
        }
    }
}

/// An environment variable set inside the container.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvVar {
    pub key: String,
    pub value: String,
}

impl EnvVar {
    pub fn new(key: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            value: value.into(),
        }
    }
}

/// The user a container's processes run as, by numeric ids so no image has
/// to know a name. Displays as Podman's `uid:gid` form, the one `User=` and
/// `podman run --user` both read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContainerUser {
    pub uid: u32,
    pub gid: u32,
}

impl ContainerUser {
    /// Root of the container.
    pub const ROOT: Self = Self { uid: 0, gid: 0 };
}

impl std::fmt::Display for ContainerUser {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}", self.uid, self.gid)
    }
}

/// How systemd reacts when the container's main process exits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestartPolicy {
    Always,
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "no delivered Unit restarts on-failure yet")
    )]
    OnFailure,
}

/// The systemd target a Unit is installed into, so it starts on boot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallTarget {
    /// `default.target`: the user session's default target, reached at boot
    /// of the Machine and, with lingering, of the server's `deploy` user.
    Default,
}

/// A container Unit, rendered as `<name>.container`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerUnit {
    /// Unit name without extension; also the systemd service name.
    pub name: String,
    pub description: Option<String>,
    pub image: PinnedImage,
    /// Podman container name. `None` lets Quadlet pick `systemd-<name>`.
    pub container_name: Option<String>,
    /// Pod Unit this container is a member of, by Unit name (without the
    /// `.pod` extension). A member publishes no port and joins no network,
    /// the pod does both (ADR 0013); `render` asserts it in debug builds.
    pub pod: Option<String>,
    /// Command run in the container, replacing the image CMD (the args after
    /// the entrypoint). `None` keeps the image default.
    pub exec: Option<String>,
    /// User the container runs as. `None` keeps the image default.
    pub user: Option<ContainerUser>,
    pub environment: Vec<EnvVar>,
    /// Network Units this container joins, by Unit name (without the
    /// `.network` extension).
    pub networks: Vec<String>,
    pub ports: Vec<PublishedPort>,
    pub volumes: Vec<VolumeMount>,
    pub restart: Option<RestartPolicy>,
    /// Seconds systemd waits for the service to start before failing it,
    /// `TimeoutStartSec=`. `None` leaves the default of the distribution.
    pub start_timeout_seconds: Option<u32>,
    /// Seconds systemd waits for the service to stop before killing it,
    /// `TimeoutStopSec=`. `None` leaves the default of the distribution.
    pub stop_timeout_seconds: Option<u32>,
    pub install: Option<InstallTarget>,
}

impl ContainerUnit {
    /// A container Unit with only the mandatory fields set.
    pub fn new(name: impl Into<String>, image: PinnedImage) -> Self {
        Self {
            name: name.into(),
            description: None,
            image,
            container_name: None,
            pod: None,
            exec: None,
            user: None,
            environment: Vec::new(),
            networks: Vec::new(),
            ports: Vec::new(),
            volumes: Vec::new(),
            restart: None,
            start_timeout_seconds: None,
            stop_timeout_seconds: None,
            install: None,
        }
    }
}

/// A network Unit, rendered as `<name>.network`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkUnit {
    /// Unit name without extension.
    pub name: String,
    pub description: Option<String>,
    /// Podman network name. `None` lets Quadlet pick `systemd-<name>`.
    pub network_name: Option<String>,
    /// Driver options as key and value, one `Options=key=value` line each.
    /// The value is never left out: Podman reads a bare `isolate` as
    /// `isolate=false`.
    pub options: Vec<(String, String)>,
}

impl NetworkUnit {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            description: None,
            network_name: None,
            options: Vec::new(),
        }
    }
}

/// A volume Unit, rendered as `<name>.volume`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VolumeUnit {
    /// Unit name without extension.
    pub name: String,
    pub description: Option<String>,
    /// Podman volume name. `None` lets Quadlet pick `systemd-<name>`.
    pub volume_name: Option<String>,
}

impl VolumeUnit {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            description: None,
            volume_name: None,
        }
    }
}

/// One `Network=` value of a pod.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PodNetwork {
    /// A network declared by a [`NetworkUnit`] of the same batch, by Unit
    /// name (without the `.network` extension).
    Unit(String),
    /// A value in the format of `podman pod create --network`, written as
    /// it is: a network mode and its options, never the name of a Unit.
    Verbatim(String),
}

/// A pod Unit, rendered as `<name>.pod`, grouping a project's containers
/// (ADR 0013). Its generated service starts and stops the whole project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PodUnit {
    /// Unit name without extension.
    pub name: String,
    pub description: Option<String>,
    /// Podman pod name. `None` lets Quadlet pick `systemd-<name>`.
    pub pod_name: Option<String>,
    /// Ports published by the pod. Members share the pod's network namespace,
    /// so publishing happens here, never on the member containers (ADR 0013).
    pub ports: Vec<PublishedPort>,
    /// Networks of the pod. Same namespace sharing: networks attach here,
    /// never on the members.
    pub networks: Vec<PodNetwork>,
    /// Seconds systemd waits for the pod's service to start before failing
    /// it, `TimeoutStartSec=`. `None` leaves the default of the distribution.
    pub start_timeout_seconds: Option<u32>,
    /// Install target of the pod's service; the project switch enables it so
    /// systemd brings the pod back at Machine boot (ADR 0017).
    pub install: Option<InstallTarget>,
    /// Persistent identity of the owning project, rendered as a leading
    /// `# FadogenProject=<identity>` comment: a later project reusing the slug
    /// must never inherit this file's desired state, and the reference
    /// reader arbitrates by this line (ADR 0017, review of PR #63).
    pub identity: Option<String>,
}

impl PodUnit {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            description: None,
            pod_name: None,
            ports: Vec::new(),
            networks: Vec::new(),
            start_timeout_seconds: None,
            install: None,
            identity: None,
        }
    }
}

/// Any Unit Fadogen can deposit, so a batch of Units is a plain `Vec<Unit>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unit {
    Container(ContainerUnit),
    Network(NetworkUnit),
    Volume(VolumeUnit),
    Pod(PodUnit),
}

impl Unit {
    /// Whether the deposit sequence starts this Unit's service explicitly.
    ///
    /// Only standalone containers are started at deposit. Networks and
    /// volumes start as dependencies of their consumers, a pod member is
    /// driven by its pod's service, and the app never starts a pod itself:
    /// systemd alone brings the enabled pods back at Machine boot (ADR 0017).
    pub fn started_on_deposit(&self) -> bool {
        match self {
            Self::Container(unit) => unit.pod.is_none(),
            Self::Network(_) | Self::Volume(_) | Self::Pod(_) => false,
        }
    }
}

impl From<ContainerUnit> for Unit {
    fn from(unit: ContainerUnit) -> Self {
        Self::Container(unit)
    }
}

impl From<NetworkUnit> for Unit {
    fn from(unit: NetworkUnit) -> Self {
        Self::Network(unit)
    }
}

impl From<VolumeUnit> for Unit {
    fn from(unit: VolumeUnit) -> Self {
        Self::Volume(unit)
    }
}

impl From<PodUnit> for Unit {
    fn from(unit: PodUnit) -> Self {
        Self::Pod(unit)
    }
}
