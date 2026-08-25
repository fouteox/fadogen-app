//! Unit model: the container, pod, network and volume definitions Spin
//! renders as Quadlet files.
//!
//! The model is deliberately restricted to the subset of Quadlet that Podman
//! 5.4 understands (ADR 0004), so the same definitions serve the local Machine
//! (Podman 6) and the servers (Podman ≥ 5.4). Every field is plain data: this
//! module performs no I/O and never talks to Podman or systemd.

use std::net::IpAddr;
use std::path::PathBuf;

/// A container image pinned to an explicit tag.
///
/// Pinning by tag is mandatory: a floating reference would make the rendered
/// Unit depend on what the registry serves the day it is pulled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinnedImage {
    /// Fully qualified repository, e.g. `docker.io/axllent/mailpit`.
    pub repository: String,
    /// Tag, e.g. `v1.30.1`.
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
    /// Publishes `port` on the same port number on the host loopback only.
    pub fn loopback(port: u16) -> Self {
        Self::loopback_to(port, port)
    }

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
    // `expect` rather than `allow`: the attribute flags itself once a
    // delivered Unit uses a named volume (project databases, server lot).
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "no delivered Unit uses a named volume yet")
    )]
    Unit(String),
}

/// A mount inside a container.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VolumeMount {
    pub source: VolumeSource,
    /// Absolute path inside the container.
    pub target: String,
    pub read_only: bool,
}

impl VolumeMount {
    pub fn host_path(source: impl Into<PathBuf>, target: impl Into<String>) -> Self {
        Self {
            source: VolumeSource::HostPath(source.into()),
            target: target.into(),
            read_only: false,
        }
    }

    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "no delivered Unit uses a named volume yet")
    )]
    pub fn unit(unit_name: impl Into<String>, target: impl Into<String>) -> Self {
        Self {
            source: VolumeSource::Unit(unit_name.into()),
            target: target.into(),
            read_only: false,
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
    pub environment: Vec<EnvVar>,
    /// Network Units this container joins, by Unit name (without the
    /// `.network` extension).
    pub networks: Vec<String>,
    pub ports: Vec<PublishedPort>,
    pub volumes: Vec<VolumeMount>,
    pub restart: Option<RestartPolicy>,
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
            environment: Vec::new(),
            networks: Vec::new(),
            ports: Vec::new(),
            volumes: Vec::new(),
            restart: None,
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
}

impl NetworkUnit {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            description: None,
            network_name: None,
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
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "no delivered Unit uses a named volume yet")
    )]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            description: None,
            volume_name: None,
        }
    }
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
    /// Network Units the pod joins, by Unit name (without the `.network`
    /// extension). Same namespace sharing: networks attach here, never on
    /// the members.
    pub networks: Vec<String>,
    /// Install target of the pod's service; the project switch enables it so
    /// systemd brings the pod back at Machine boot (ADR 0017).
    pub install: Option<InstallTarget>,
}

impl PodUnit {
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "the project emitter (#45) will construct pods")
    )]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            description: None,
            pod_name: None,
            ports: Vec::new(),
            networks: Vec::new(),
            install: None,
        }
    }
}

/// Any Unit Spin can deposit, so a batch of Units is a plain `Vec<Unit>`.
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
