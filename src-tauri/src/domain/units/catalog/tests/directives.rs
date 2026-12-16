use super::*;
use std::collections::HashMap;

/// Directives documented in `podman-systemd.unit(5)` of Podman 5.4.0
/// (`docs/source/markdown/podman-systemd.unit.5.md` at tag v5.4.0), plus
/// the plain systemd sections Quadlet passes through, whatever the type
/// of the file: the generator starts from a copy of the whole file and
/// renames the type section alone, a `.pod` included (`ConvertPod`,
/// `pkg/systemd/quadlet/quadlet.go`). Anything outside this list would
/// only be read by a newer Podman, which ADR 0004 forbids.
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
        // Comments are inert for systemd and the Quadlet generator
        // (the pod's identity line rides in one).
        if line.starts_with('#') {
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
fn no_unit_ever_emits_autoupdate_or_an_explicit_pull() {
    // ADR 0015: `AutoUpdate=` is never emitted (podman-auto-update
    // compares digests of one tag, inoperative on pinned tags), and
    // `Pull=` stays at Quadlet's `missing` default, the safety net
    // under the explicit pre-pull, harmless on an immutable tag.
    let database = mariadb();
    let cache = redis();
    let mut spec = spec();
    spec.database = Some(&database);
    spec.cache = Some(&cache);
    let mut units = fadogen_units(&spec.host.network);
    units.extend(project_units(&spec));
    for unit in units {
        let rendered = unit.render();
        for line in rendered.lines() {
            assert!(
                !line.starts_with("AutoUpdate=") && !line.starts_with("Pull="),
                "{}: {line} must not be emitted (ADR 0015)",
                unit.file_name()
            );
        }
    }
}

#[test]
fn delivered_units_only_use_podman_5_4_directives() {
    for unit in fadogen_units(&spec().host.network) {
        assert_podman_5_4_vocabulary(&unit);
    }
}

#[test]
fn project_units_only_use_podman_5_4_directives() {
    // Both desired states: the [Install] section only exists on the
    // switched-on rendering, so each variant exercises its own shape.
    // The stateful members ride along so their directives (Exec, named
    // volumes) are checked too.
    let database = mariadb();
    let cache = redis();
    // Both platforms too: the Linux member adds its user, and its mount
    // option `z` is in the `--volume` list of podman-run(1) at v5.4.0.
    for (enabled, base) in [
        (true, spec()),
        (false, spec()),
        (true, linux_spec()),
        (false, linux_spec()),
    ] {
        let spec = ProjectPodSpec {
            enabled,
            database: Some(&database),
            cache: Some(&cache),
            ..base
        };
        for unit in project_units(&spec) {
            assert_podman_5_4_vocabulary(&unit);
        }
    }
}
