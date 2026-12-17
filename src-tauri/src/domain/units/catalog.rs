//! The Units Fadogen delivers: the static catalog (the `fadogen` network) and
//! the dynamic per-project catalog (one pod, its FrankenPHP container, and
//! the stateful members, database and cache, with their named volumes).
//!
//! Definitions only; depositing and starting them is the orchestration's job.

mod connection;
mod images;
mod members;
mod names;
mod php;
mod spec;
mod volumes;

pub(crate) use connection::*;
pub use images::*;
pub use members::*;
pub use names::*;
pub use php::*;
pub use spec::*;
pub use volumes::*;

use super::model::{
    ContainerUnit, ContainerUser, EnvVar, InstallTarget, MountRelabel, NetworkUnit, PinnedImage,
    PodNetwork, PodUnit, PodmanSecret, PublishedPort, RestartPolicy, SecretMount, Unit,
    VolumeMount, VolumeUnit,
};
use super::quadlet::Quadlet;
use crate::domain::services::php::model::PhpConfig;

/// Name of the network Unit every Fadogen container joins.
pub const FADOGEN_NETWORK_UNIT: &str = "fadogen";

/// Address every member of a pod reaches another member on: they share one
/// network namespace (ADR 0013).
const POD_LOOPBACK: &str = "127.0.0.1";

/// S3 port of a Garage member inside its pod, with the RPC and admin ports
/// the configuration derives beside it. A constant and not the `.env`'s
/// port: the member reads its port in a configuration file that lives in a
/// volume, written at a gesture, and a port that followed the `.env` would
/// go stale at every redeposit no gesture drives. The PHP member is pinned
/// to this address instead, a real variable outranking the `.env`.
pub const GARAGE_MEMBER_S3_PORT: u16 = 3900;

/// Every port the Garage member binds inside its pod: S3, then the RPC and
/// admin ports the configuration derives beside it
/// ([`GarageConfig::derived_ports`](crate::domain::services::garage::model::GarageConfig::derived_ports)).
pub const GARAGE_MEMBER_PORTS: [u16; 3] = [
    GARAGE_MEMBER_S3_PORT,
    GARAGE_MEMBER_S3_PORT + 1,
    GARAGE_MEMBER_S3_PORT + 3,
];

/// Peering port of a Typesense member, the server's default, bound beside
/// its API port.
pub const TYPESENSE_MEMBER_PEERING_PORT: u16 = 8107;

/// Where the Garage member reads its configuration, in its first volume.
pub const GARAGE_MEMBER_CONFIG_DIR: &str = "/etc/garage";
pub const GARAGE_MEMBER_CONFIG_PATH: &str = "/etc/garage/garage.toml";
pub const GARAGE_MEMBER_META_DIR: &str = "/var/lib/garage/meta";
pub const GARAGE_MEMBER_DATA_DIR: &str = "/var/lib/garage/data";

/// Seconds the service of a project pod, and of each of its members, may
/// take to start. The default is the distribution's, 45 s on Fedora 42 and
/// 90 s on Debian 13: written out, the same file behaves the same on every
/// host.
const PROJECT_START_TIMEOUT_SECONDS: u32 = 90;

/// The pod grouping one project's containers (ADR 0013): its generated
/// service starts and stops the whole project.
///
/// Network-facing directives live here, never on the members: the pod takes
/// the network its host gives it and publishes the project's allocated port
/// to FrankenPHP's HTTP port on the host loopback (ADR 0014). A switched-on
/// project gets an `[Install]` section so systemd brings the pod back at
/// Machine boot; a switched-off one gets none, the section's presence in the
/// deposited file is the desired state, `systemctl --user enable` being
/// refused on Quadlet-generated services (ADR 0017).
pub fn project_pod(spec: &ProjectPodSpec) -> PodUnit {
    assert_shell_safe_slug(spec.slug);
    assert_shell_safe_volume_key(spec.volume_key);
    let name = project_pod_unit_name(spec.slug);
    let mut unit = PodUnit::new(&name);
    unit.description = Some(format!("Fadogen project {}", spec.slug));
    unit.pod_name = Some(name);
    unit.networks = vec![spec.host.network.clone()];
    unit.ports = vec![PublishedPort::loopback_to(
        spec.container_port,
        FRANKENPHP_HTTP_PORT,
    )];
    unit.start_timeout_seconds = Some(PROJECT_START_TIMEOUT_SECONDS);
    unit.install = spec.enabled.then_some(InstallTarget::Default);
    // The project's persistent identity travels in the deposited file: a
    // later project reusing the slug must never inherit its desired state
    // (review of PR #63).
    unit.identity = Some(spec.volume_key.into());
    unit
}

/// Every member file this project's current spec does NOT emit, among all
/// the files a past `.env` may have deposited: every member container but
/// the PHP one, and one volume per known key. The redeposit removes them so a
/// service dropped from the `.env` (or moved to another engine) can never
/// restart with the pod. Dependency order, volumes first: removal stops in
/// reverse. The named volumes themselves survive in the Machine, only the
/// Unit files go, the purge stays an explicit gesture (ADR 0017).
pub fn project_stale_member_units(spec: &ProjectPodSpec) -> Vec<Unit> {
    assert_shell_safe_slug(spec.slug);
    assert_shell_safe_volume_key(spec.volume_key);
    let emitted: Vec<String> = project_members(spec)
        .into_iter()
        .flat_map(|(volumes, container)| {
            volumes
                .iter()
                .map(Quadlet::file_name)
                .chain([container.file_name()])
                .collect::<Vec<_>>()
        })
        .collect();

    let pod_name = project_pod_unit_name(spec.slug);
    let mut candidates: Vec<Unit> = member_volume_keys()
        .iter()
        .map(|key| VolumeUnit::new(member_volume_name(spec.slug, spec.volume_key, key)).into())
        .collect();
    for role in MEMBER_CONTAINER_ROLES.iter().filter(|role| **role != "php") {
        // Removal only reads names; the image is the constructor's toll.
        candidates.push(
            ContainerUnit::new(format!("{pod_name}-{role}"), removal_placeholder_image()).into(),
        );
    }
    candidates.retain(|unit| !emitted.contains(&unit.file_name()));
    candidates
}

/// The `fadogen` network, shared by every container Fadogen runs. It is
/// strictly isolated: no traffic to any other network, whether that one
/// carries the option or not. Podman 6 isolates a bridge this way when the
/// option is absent, Podman 5.4 only when it is written (ADR 0025).
pub fn fadogen_network() -> NetworkUnit {
    let mut unit = NetworkUnit::new(FADOGEN_NETWORK_UNIT);
    unit.description = Some("Fadogen network".into());
    unit.network_name = Some(FADOGEN_NETWORK_UNIT.into());
    unit.options = vec![("isolate".into(), "strict".into())];
    unit
}

/// One Unit a past release deposited that Fadogen no longer delivers. Only
/// the two names a removal needs are kept, the file to delete and the
/// service to stop first (ADR 0013), frozen exactly as they were written
/// into the Machine: nothing derives them again, and no image, volume or
/// port of a definition Fadogen has stopped honouring survives here.
pub struct RetiredUnit {
    pub file_name: &'static str,
    pub service_name: &'static str,
}

/// The Units the reconciliation removes from a Machine that still holds
/// them. Mailpit left the catalog with ADR 0025: its container published
/// the same 1025 and 8025 as the native binary, which now serves both
/// modes, so a surviving deposit would fight it for the ports.
pub const RETIRED_UNITS: &[RetiredUnit] = &[RetiredUnit {
    file_name: "mailpit.container",
    service_name: "mailpit.service",
}];

/// The network Unit behind `pod_network`, `None` for a pod network written
/// as it is, which has no Unit to deliver.
pub fn pod_network_unit(pod_network: &PodNetwork) -> Option<NetworkUnit> {
    match pod_network {
        PodNetwork::Unit(name) if name == FADOGEN_NETWORK_UNIT => Some(fadogen_network()),
        PodNetwork::Unit(_) | PodNetwork::Verbatim(_) => None,
    }
}

/// Every Unit Fadogen deposits beside the projects, given the network their
/// pods take. Mailpit left the catalog with ADR 0025, the shared services
/// are native and the pods join them on the host gateway, so the network
/// Unit the pods join, which isolates them from the user's other containers,
/// is the whole static catalog, and pods that join none leave it empty.
pub fn fadogen_units(pod_network: &PodNetwork) -> Vec<Unit> {
    pod_network_unit(pod_network)
        .into_iter()
        .map(Unit::from)
        .collect()
}

/// Every Unit of one project: pod first so its members can reference it,
/// then each stateful member, its volumes before its container.
pub fn project_units(spec: &ProjectPodSpec) -> Vec<Unit> {
    let mut units = vec![project_pod(spec).into(), project_php(spec).into()];
    for (volumes, container) in project_members(spec) {
        units.extend(volumes.into_iter().map(Unit::from));
        units.push(container.into());
    }
    units
}

#[cfg(test)]
mod tests;
