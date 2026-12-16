use tokio::sync::RwLock;

use super::*;
use crate::domain::services::mode::machine::MachineState;
use crate::domain::services::mode::status::{get_mode_status, observable_units};

#[sqlx::test]
async fn mode_status_reports_the_machine_state_when_the_engine_is_available(pool: SqlitePool) {
    let (_unit_dir, unit_paths) = test_unit_paths();
    let caddy_running = RwLock::new(None);
    let podman = ScriptedPodman::new()
        .version(Some("6.0.2"))
        .machines(vec![Machine {
            name: crate::infra::podman::DEFAULT_MACHINE_NAME.into(),
            running: false,
            starting: false,
        }]);

    let status = get_mode_status(
        &podman,
        Platform::MACOS_ARM64,
        Some(&unit_paths),
        &caddy_running,
        &pool,
    )
    .await;

    assert!(status.has_machine);
    assert_eq!(status.machine, Some(MachineState::Stopped));
    // Native mode, Machine not running: the Units are not probed at all.
    assert_eq!(status.units, None);
    assert_eq!(
        podman.calls(),
        vec![PodmanCall::ClientVersion, PodmanCall::ListMachines]
    );
}

#[sqlx::test]
async fn mode_status_offers_the_container_mode_on_windows_with_its_machine(pool: SqlitePool) {
    // Windows runs the Container mode in the WSL Machine of Podman
    // (issue #234): an Engine above the floor and a WSL that can run
    // the Machine leave nothing blocking it, and the dashboard reads a
    // Machine as on macOS.
    let (_unit_dir, unit_paths) = test_unit_paths();
    let caddy_running = RwLock::new(None);
    let podman = ScriptedPodman::new()
        .version(Some("6.1.2"))
        .wsl_status(Ok(Some(crate::infra::podman::WslStatus::Ready)))
        .machines(vec![Machine {
            name: crate::infra::podman::DEFAULT_MACHINE_NAME.into(),
            running: false,
            starting: false,
        }]);

    let status = get_mode_status(
        &podman,
        Platform {
            os: "windows",
            arch: "x86_64",
        },
        Some(&unit_paths),
        &caddy_running,
        &pool,
    )
    .await;

    assert!(status.podman.platform_supported);
    assert_eq!(status.podman.unavailable_reason, None);
    assert!(status.has_machine);
    assert_eq!(status.machine, Some(MachineState::Stopped));
}

#[sqlx::test]
async fn mode_status_on_a_local_host_says_no_machine_and_observes_the_units(pool: SqlitePool) {
    // A local host has no Machine to list and is always ready: the
    // Units are observed straight away. No machine list is scripted, so
    // a `podman machine list` would panic.
    // The pods of a local host carry their own network, so the static
    // catalog is empty there and only the deposited pod is asked about.
    let (_unit_dir, unit_paths) = test_unit_paths();
    create_project(&pool, "alpha", "8.4").await;
    std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
    projects::write_pod_copy(&unit_paths.reference_dir, "alpha", "a1b2c3d4", true);
    let caddy_running = RwLock::new(None);
    let podman = ScriptedPodman::on(Channel::Local)
        .version(Some("6.0.2"))
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(0),
            stdout: "active\n".into(),
            ..Default::default()
        });

    let status = get_mode_status(
        &podman,
        Platform::MACOS_ARM64,
        Some(&unit_paths),
        &caddy_running,
        &pool,
    )
    .await;

    assert!(!status.has_machine);
    assert_eq!(status.machine, None);
    let names: Vec<String> = status
        .units
        .expect("the Units are observed")
        .into_iter()
        .map(|unit| unit.name)
        .collect();
    assert_eq!(names, ["fadogen-alpha-pod.service"]);
    assert!(!podman.calls().contains(&PodmanCall::ListMachines));
}

#[sqlx::test]
async fn mode_status_on_a_local_host_says_no_machine_even_without_an_engine(pool: SqlitePool) {
    let caddy_running = RwLock::new(None);
    let podman = ScriptedPodman::on(Channel::Local).version(None);

    let status = get_mode_status(&podman, Platform::MACOS_ARM64, None, &caddy_running, &pool).await;

    assert!(!status.has_machine);
    assert_eq!(status.machine, None);
    assert_eq!(podman.calls(), vec![PodmanCall::ClientVersion]);
}

#[sqlx::test]
async fn mode_status_reports_the_units_with_a_container_project_on_a_running_machine(
    pool: SqlitePool,
) {
    let (_unit_dir, unit_paths) = test_unit_paths();
    // One container project is what makes the Machine worth observing
    // (ADR 0025).
    create_project(&pool, "alpha", "8.4").await;
    let caddy_running = RwLock::new(None);
    let podman = ScriptedPodman::new()
        .version(Some("6.0.2"))
        .machines(running_default_machine())
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(0),
            stdout: "active\n".into(),
            ..Default::default()
        });

    let status = get_mode_status(
        &podman,
        Platform::MACOS_ARM64,
        Some(&unit_paths),
        &caddy_running,
        &pool,
    )
    .await;

    assert_eq!(status.machine, Some(MachineState::Running));
    assert_eq!(
        status.units,
        Some(vec![units::UnitStatus {
            name: "fadogen-network.service".into(),
            active: true,
            desired_active: true,
            project: None,
        }])
    );
}

#[sqlx::test]
async fn mode_status_observes_the_deposited_project_units_too(pool: SqlitePool) {
    // A failed project pod, or a failed member of a healthy pod, must
    // be visible: the observation covers the static catalog AND every
    // deposited project Unit, derived from the host reference copies
    // with no database resolution, so a deleted project's still
    // deposited pod shows too. Each answer carries its owning project,
    // which is what sends it to that project's page instead of the
    // dashboard's catalog section.
    let (_unit_dir, unit_paths) = test_unit_paths();
    create_project(&pool, "alpha", "8.4").await;
    std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
    projects::write_pod_copy(&unit_paths.reference_dir, "alpha", "a1b2c3d4", false);
    std::fs::write(
        unit_paths.reference_dir.join("fadogen-alpha-php.container"),
        "[Container]\n",
    )
    .unwrap();
    let caddy_running = RwLock::new(None);
    let podman = ScriptedPodman::new()
        .version(Some("6.0.2"))
        .machines(running_default_machine())
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(3),
            stdout: "active\nfailed\nfailed\n".into(),
            ..Default::default()
        });

    let status = get_mode_status(
        &podman,
        Platform::MACOS_ARM64,
        Some(&unit_paths),
        &caddy_running,
        &pool,
    )
    .await;

    assert_eq!(
        podman.calls()[2],
        PodmanCall::ssh(&[
            "systemctl",
            "--user",
            "is-active",
            "fadogen-network.service",
            "fadogen-alpha-pod.service",
            "fadogen-alpha-php.service",
        ])
    );
    assert_eq!(
        status.units,
        Some(vec![
            units::UnitStatus {
                name: "fadogen-network.service".into(),
                active: true,
                desired_active: true,
                project: None,
            },
            // The deposited pod carries no [Install]: expected off, so
            // neither it nor the member its service drives may be
            // painted as failed.
            units::UnitStatus {
                name: "fadogen-alpha-pod.service".into(),
                active: false,
                desired_active: false,
                project: Some(units::ProjectUnit {
                    identity: "a1b2c3d4".into(),
                    role: units::UnitRole::Pod,
                }),
            },
            units::UnitStatus {
                name: "fadogen-alpha-php.service".into(),
                active: false,
                desired_active: false,
                project: Some(units::ProjectUnit {
                    identity: "a1b2c3d4".into(),
                    role: units::UnitRole::Php,
                }),
            },
        ])
    );
}

#[test]
fn observable_units_attribute_every_deposited_unit_to_its_project() {
    // The same list feeds the dashboard observation and the log
    // allowlist: the catalog belongs to no project, and is all the
    // dashboard section keeps, while a pod AND its members carry the
    // identity the deposited `.pod` records, which is how a project's
    // own page picks its Units out of one global observation
    // (ADR 0017). Pod first, then the members in catalog order.
    let (_unit_dir, unit_paths) = test_unit_paths();
    std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
    projects::write_pod_copy(&unit_paths.reference_dir, "alpha", "a1b2c3d4", true);
    for role in ["db", "php", "cache"] {
        std::fs::write(
            unit_paths
                .reference_dir
                .join(format!("fadogen-alpha-{role}.container")),
            "[Container]\n",
        )
        .unwrap();
    }

    let units = observable_units(&unit_paths, Channel::Machine).unwrap();

    assert_eq!(
        units::observed(&units),
        [
            ("fadogen-network.service", None, true),
            ("fadogen-alpha-pod.service", Some("a1b2c3d4"), true),
            ("fadogen-alpha-php.service", Some("a1b2c3d4"), true),
            ("fadogen-alpha-db.service", Some("a1b2c3d4"), true),
            ("fadogen-alpha-cache.service", Some("a1b2c3d4"), true),
        ]
    );
}

#[test]
fn a_local_host_observes_no_shared_network_beside_its_project_units() {
    // Over a local channel the pods join no network Unit (ADR 0025):
    // the observation, and the log allowlist it feeds, hold the
    // project Units alone.
    let (_unit_dir, unit_paths) = test_unit_paths();
    std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
    projects::write_pod_copy(&unit_paths.reference_dir, "alpha", "a1b2c3d4", true);
    std::fs::write(
        unit_paths.reference_dir.join("fadogen-alpha-php.container"),
        "[Container]\n",
    )
    .unwrap();

    let units = observable_units(&unit_paths, Channel::Local).unwrap();

    assert_eq!(
        units::observed(&units),
        [
            ("fadogen-alpha-pod.service", Some("a1b2c3d4"), true),
            ("fadogen-alpha-php.service", Some("a1b2c3d4"), true),
        ]
    );
}

#[test]
fn the_members_of_a_switched_off_pod_are_expected_inactive_too() {
    // A pod deposited without its [Install] is off on purpose, and its
    // members are driven by its service alone: painting them as failed
    // would turn a deliberate switch-off into three red dots (review
    // of PR #63).
    let (_unit_dir, unit_paths) = test_unit_paths();
    std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
    projects::write_pod_copy(&unit_paths.reference_dir, "alpha", "a1b2c3d4", false);
    std::fs::write(
        unit_paths.reference_dir.join("fadogen-alpha-php.container"),
        "[Container]\n",
    )
    .unwrap();

    let units = observable_units(&unit_paths, Channel::Machine).unwrap();

    assert_eq!(
        units::observed(&units),
        [
            ("fadogen-network.service", None, true),
            ("fadogen-alpha-pod.service", Some("a1b2c3d4"), false),
            ("fadogen-alpha-php.service", Some("a1b2c3d4"), false),
        ]
    );
}

#[test]
fn a_deposited_unit_no_pod_copy_can_attribute_is_not_observed() {
    // Only the `.pod` copy names the owning project: a member left
    // behind by a partial deposit, and a pod whose copy carries no
    // identity line, belong to nobody. Attributing them to the catalog
    // would show a project's container in the dashboard section the
    // catalog owns. Each is ISOLATED, like an unreadable copy: the
    // healthy projects stay observed (review of PR #63).
    let (_unit_dir, unit_paths) = test_unit_paths();
    std::fs::create_dir_all(&unit_paths.reference_dir).unwrap();
    std::fs::write(
        unit_paths
            .reference_dir
            .join("fadogen-orphan-php.container"),
        "[Container]\n",
    )
    .unwrap();
    std::fs::write(
        unit_paths.reference_dir.join("fadogen-nameless.pod"),
        "[Pod]\n",
    )
    .unwrap();
    projects::write_pod_copy(&unit_paths.reference_dir, "alpha", "a1b2c3d4", true);

    let units = observable_units(&unit_paths, Channel::Machine).unwrap();

    assert_eq!(
        units::observed(&units),
        [
            ("fadogen-network.service", None, true),
            ("fadogen-alpha-pod.service", Some("a1b2c3d4"), true),
        ]
    );
}

#[sqlx::test]
async fn mode_status_skips_the_machine_when_the_engine_is_unavailable(pool: SqlitePool) {
    let (_unit_dir, unit_paths) = test_unit_paths();
    let caddy_running = RwLock::new(None);
    let podman = ScriptedPodman::new().version(None);

    let status = get_mode_status(
        &podman,
        Platform::MACOS_ARM64,
        Some(&unit_paths),
        &caddy_running,
        &pool,
    )
    .await;

    assert_eq!(status.machine, None);
    assert_eq!(podman.calls(), vec![PodmanCall::ClientVersion]);
}

#[sqlx::test]
async fn mode_status_degrades_a_failed_machine_observation_to_unknown(pool: SqlitePool) {
    let (_unit_dir, unit_paths) = test_unit_paths();
    let caddy_running = RwLock::new(None);
    let podman = ScriptedPodman::new()
        .version(Some("6.0.2"))
        .machines_result(Err(command_failed("machine list", "cannot connect")));

    let status = get_mode_status(
        &podman,
        Platform::MACOS_ARM64,
        Some(&unit_paths),
        &caddy_running,
        &pool,
    )
    .await;

    assert_eq!(status.machine, None);
    assert!(status.podman.unavailable_reason.is_none());
}
