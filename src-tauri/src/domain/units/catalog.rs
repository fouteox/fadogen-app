//! The Units Spin delivers: the `spin` network and the Mailpit container.
//!
//! Definitions only; depositing and starting them is the orchestration's job.

use super::model::{
    ContainerUnit, EnvVar, InstallTarget, NetworkUnit, PinnedImage, PublishedPort, RestartPolicy,
    Unit, VolumeMount,
};
use crate::domain::services::mailpit::{MAILPIT_SMTP_PORT, MAILPIT_UI_PORT};
use std::path::Path;

/// Name of the network Unit every Spin container joins.
pub const SPIN_NETWORK_UNIT: &str = "spin";

/// Name of the Mailpit container Unit.
pub const MAILPIT_UNIT: &str = "mailpit";

/// Official Mailpit image, pinned to the same release as the bundled binary
/// (`scripts/setup-binaries.ts`).
pub const MAILPIT_IMAGE_REPOSITORY: &str = "docker.io/axllent/mailpit";
pub const MAILPIT_IMAGE_TAG: &str = "v1.30.1";

/// Mount point of the Mailpit data directory inside the container.
const MAILPIT_DATA_MOUNT: &str = "/data";

/// The `spin` network, shared by every container Spin runs.
pub fn spin_network() -> NetworkUnit {
    let mut unit = NetworkUnit::new(SPIN_NETWORK_UNIT);
    unit.description = Some("Spin network".into());
    unit.network_name = Some(SPIN_NETWORK_UNIT.into());
    unit
}

/// Mailpit as a container Unit.
///
/// `data_dir` is Spin's Mailpit data directory on the host: the container
/// stores `mailpit.db` there, so native and container modes share one mail
/// history. Ports are published on the host loopback only, like the native
/// binary binds them; inside the Machine the host IP is honoured by gvproxy on
/// the host and stripped in the VM.
pub fn mailpit(data_dir: &Path) -> ContainerUnit {
    let mut unit = ContainerUnit::new(
        MAILPIT_UNIT,
        PinnedImage::new(MAILPIT_IMAGE_REPOSITORY, MAILPIT_IMAGE_TAG),
    );
    unit.description = Some("Spin Mailpit".into());
    unit.container_name = Some(format!("spin-{MAILPIT_UNIT}"));
    unit.environment = vec![EnvVar::new(
        "MP_DATABASE",
        format!("{MAILPIT_DATA_MOUNT}/mailpit.db"),
    )];
    unit.networks = vec![SPIN_NETWORK_UNIT.into()];
    unit.ports = vec![
        PublishedPort::loopback(MAILPIT_SMTP_PORT),
        PublishedPort::loopback(MAILPIT_UI_PORT),
    ];
    unit.volumes = vec![VolumeMount::host_path(data_dir, MAILPIT_DATA_MOUNT)];
    unit.restart = Some(RestartPolicy::Always);
    unit.install = Some(InstallTarget::Default);
    unit
}

/// Every Unit Spin deposits, in dependency order (network first).
pub fn spin_units(mailpit_data_dir: &Path) -> Vec<Unit> {
    vec![spin_network().into(), mailpit(mailpit_data_dir).into()]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::units::quadlet::Quadlet;
    use std::collections::HashMap;

    const DATA_DIR: &str = "/Users/dev/Library/Application Support/app.spin.dev/data/mailpit";

    #[test]
    fn mailpit_unit_renders_as_expected() {
        let unit = mailpit(Path::new(DATA_DIR));
        assert_eq!(unit.file_name(), "mailpit.container");
        let expected = "\
[Unit]
Description=Spin Mailpit

[Container]
Image=docker.io/axllent/mailpit:v1.30.1
ContainerName=spin-mailpit
Environment=MP_DATABASE=/data/mailpit.db
Network=spin.network
PublishPort=127.0.0.1:1025:1025
PublishPort=127.0.0.1:8025:8025
Volume=/Users/dev/Library/Application Support/app.spin.dev/data/mailpit:/data

[Service]
Restart=always

[Install]
WantedBy=default.target
";
        assert_eq!(unit.render(), expected);
    }

    #[test]
    fn mailpit_image_tag_matches_the_bundled_binary_release() {
        // `scripts/setup-binaries.ts` pins the native binary; the container
        // image must follow it so both modes run the same Mailpit.
        let script = include_str!("../../../../scripts/setup-binaries.ts");
        let pinned = script
            .lines()
            .find_map(|line| line.strip_prefix("const MAILPIT_VERSION = \""))
            .and_then(|rest| rest.strip_suffix("\";"))
            .expect("MAILPIT_VERSION constant in scripts/setup-binaries.ts");
        assert_eq!(MAILPIT_IMAGE_TAG, pinned);
    }

    #[test]
    fn spin_network_unit_renders_as_expected() {
        let unit = spin_network();
        assert_eq!(unit.file_name(), "spin.network");
        assert_eq!(
            unit.render(),
            "[Unit]\nDescription=Spin network\n\n[Network]\nNetworkName=spin\n"
        );
    }

    #[test]
    fn spin_units_lists_the_network_before_its_containers() {
        let names: Vec<String> = spin_units(Path::new(DATA_DIR))
            .iter()
            .map(Quadlet::file_name)
            .collect();
        assert_eq!(names, ["spin.network", "mailpit.container"]);
    }

    /// Directives documented in `podman-systemd.unit(5)` of Podman 5.4.0
    /// (`docs/source/markdown/podman-systemd.unit.5.md` at tag v5.4.0), plus
    /// the plain systemd sections Quadlet passes through. Anything outside
    /// this list would only be read by a newer Podman, which ADR 0004 forbids.
    fn podman_5_4_directives() -> HashMap<&'static str, &'static [&'static str]> {
        HashMap::from([
            ("[Unit]", &["Description", "After", "Requires", "Wants"][..]),
            (
                "[Container]",
                &[
                    "AddCapability",
                    "AddDevice",
                    "AddHost",
                    "Annotation",
                    "AutoUpdate",
                    "CgroupsMode",
                    "ContainerName",
                    "ContainersConfModule",
                    "DNS",
                    "DNSOption",
                    "DNSSearch",
                    "DropCapability",
                    "Entrypoint",
                    "Environment",
                    "EnvironmentFile",
                    "EnvironmentHost",
                    "Exec",
                    "ExposeHostPort",
                    "GIDMap",
                    "GlobalArgs",
                    "Group",
                    "GroupAdd",
                    "HealthCmd",
                    "HealthInterval",
                    "HealthLogDestination",
                    "HealthMaxLogCount",
                    "HealthMaxLogSize",
                    "HealthOnFailure",
                    "HealthRetries",
                    "HealthStartPeriod",
                    "HealthStartupCmd",
                    "HealthStartupInterval",
                    "HealthStartupRetries",
                    "HealthStartupSuccess",
                    "HealthStartupTimeout",
                    "HealthTimeout",
                    "HostName",
                    "Image",
                    "IP",
                    "IP6",
                    "Label",
                    "LogDriver",
                    "LogOpt",
                    "Mask",
                    "Mount",
                    "Network",
                    "NetworkAlias",
                    "NoNewPrivileges",
                    "Notify",
                    "PidsLimit",
                    "Pod",
                    "PodmanArgs",
                    "PublishPort",
                    "Pull",
                    "ReadOnly",
                    "ReadOnlyTmpfs",
                    "Rootfs",
                    "RunInit",
                    "SeccompProfile",
                    "Secret",
                    "SecurityLabelDisable",
                    "SecurityLabelFileType",
                    "SecurityLabelLevel",
                    "SecurityLabelNested",
                    "SecurityLabelType",
                    "ShmSize",
                    "StartWithPod",
                    "StopSignal",
                    "StopTimeout",
                    "SubGIDMap",
                    "SubUIDMap",
                    "Sysctl",
                    "Timezone",
                    "Tmpfs",
                    "UIDMap",
                    "Ulimit",
                    "Unmask",
                    "User",
                    "UserNS",
                    "Volume",
                    "WorkingDir",
                ][..],
            ),
            (
                "[Pod]",
                &[
                    "AddHost",
                    "ContainersConfModule",
                    "DNS",
                    "DNSOption",
                    "DNSSearch",
                    "GIDMap",
                    "GlobalArgs",
                    "IP",
                    "IP6",
                    "Network",
                    "NetworkAlias",
                    "PodmanArgs",
                    "PodName",
                    "PublishPort",
                    "ServiceName",
                    "ShmSize",
                    "SubGIDMap",
                    "SubUIDMap",
                    "UIDMap",
                    "UserNS",
                    "Volume",
                ][..],
            ),
            (
                "[Network]",
                &[
                    "ContainersConfModule",
                    "DisableDNS",
                    "DNS",
                    "Driver",
                    "Gateway",
                    "GlobalArgs",
                    "Internal",
                    "IPAMDriver",
                    "IPRange",
                    "IPv6",
                    "Label",
                    "NetworkName",
                    "Options",
                    "PodmanArgs",
                    "Subnet",
                ][..],
            ),
            (
                "[Volume]",
                &[
                    "ContainersConfModule",
                    "Copy",
                    "Device",
                    "Driver",
                    "GlobalArgs",
                    "Group",
                    "Image",
                    "Label",
                    "Options",
                    "PodmanArgs",
                    "Type",
                    "User",
                    "VolumeName",
                ][..],
            ),
            ("[Service]", &["Restart", "TimeoutStartSec"][..]),
            ("[Install]", &["WantedBy", "RequiredBy", "Alias"][..]),
        ])
    }

    /// Asserts every section and directive of `unit` is in the Podman 5.4
    /// whitelist. The whitelist is entirely `'static`, so it is built once
    /// for all units and tests.
    fn assert_podman_5_4_vocabulary(unit: &Unit) {
        static ALLOWED: std::sync::LazyLock<HashMap<&'static str, &'static [&'static str]>> =
            std::sync::LazyLock::new(podman_5_4_directives);
        let allowed = &*ALLOWED;
        let rendered = unit.render();
        let mut section = None;
        for line in rendered.lines() {
            if line.is_empty() {
                continue;
            }
            if line.starts_with('[') {
                section = Some(line);
                assert!(
                    allowed.contains_key(line),
                    "{}: unknown section {line}",
                    unit.file_name()
                );
                continue;
            }
            let section = section.expect("directive before any section");
            let (key, _) = line
                .split_once('=')
                .unwrap_or_else(|| panic!("{}: malformed line {line}", unit.file_name()));
            assert!(
                allowed[section].contains(&key),
                "{}: {key}= in {section} is not a Podman 5.4 directive",
                unit.file_name()
            );
        }
    }

    #[test]
    fn delivered_units_only_use_podman_5_4_directives() {
        for unit in spin_units(Path::new(DATA_DIR)) {
            assert_podman_5_4_vocabulary(&unit);
        }
    }

    #[test]
    fn pod_grouping_and_named_volumes_only_use_podman_5_4_directives() {
        // The pod socle (#43) is not delivered by `spin_units` yet: exercise
        // every directive it renders on units shaped like a project pod.
        use crate::domain::units::model::{PodUnit, PublishedPort, VolumeMount, VolumeUnit};

        let mut pod = PodUnit::new("web");
        pod.description = Some("Project web".into());
        pod.pod_name = Some("spin-web".into());
        pod.ports = vec![PublishedPort::loopback_to(8080, 80)];
        pod.networks = vec![SPIN_NETWORK_UNIT.into()];
        pod.install = Some(InstallTarget::Default);

        let mut member = ContainerUnit::new(
            "web-php",
            PinnedImage::new("docker.io/serversideup/php", "8.4-frankenphp"),
        );
        member.pod = Some("web".into());
        member.volumes = vec![VolumeMount::unit("web-data", "/data")];
        member.restart = Some(RestartPolicy::OnFailure);

        let volume = VolumeUnit::new("web-data");

        for unit in [Unit::from(pod), member.into(), volume.into()] {
            assert_podman_5_4_vocabulary(&unit);
        }
    }
}
