use super::*;

#[sqlx::test]
async fn a_platform_without_a_native_garage_gets_the_member_configured_then_initialized(
    pool: SqlitePool,
) {
    // The gesture asks the platform once, and only about the service
    // the project uses with no member deposited. The answer gives the
    // pod its Garage member: its image is made present with the PHP
    // one, its configuration is written before the pod starts, and its
    // cluster is initialized once the member is up (ADR 0025).
    let (_unit_dir, unit_paths) = test_unit_paths();
    let project = project_storing_on_s3(&pool, "storing").await;
    claim_port(&pool, &project.id, 20778).await;
    let active = || crate::infra::podman::CommandOutput {
        code: Some(0),
        stdout: "active\n".into(),
        stderr: String::new(),
    };
    let status = || crate::infra::podman::CommandOutput {
        code: Some(0),
        stdout: "563e1ac825ee3323  storing  127.0.0.1:3901  NO ROLE ASSIGNED\n".into(),
        stderr: String::new(),
    };
    let podman = ScriptedPodman::new()
        .ssh_output(ok_ssh()) // image exists: php
        .ssh_output(ok_ssh()) // image exists: garage
        .ssh_output(ok_ssh()) // the configuration, through tee
        .ssh_output(ok_ssh()) // batched deposit
        .ssh_output(ok_ssh()) // daemon-reload
        .ssh_output(ok_ssh()) // restart of the pod
        .ssh_output(active()) // the member has settled
        .ssh_output(status()) // ready
        .ssh_output(status()) // node id
        .ssh_output(ok_ssh()) // layout assign
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(0),
            stdout: "    garage layout apply --version 1\n".into(),
            stderr: String::new(),
        }) // layout show, the role change staged
        .ssh_output(ok_ssh()) // layout apply
        .ssh_output(ok_ssh()) // key import
        .ssh_output(ok_ssh()) // key allow
        .ssh_output(ok_ssh()) // bucket create
        .ssh_output(ok_ssh()); // bucket allow
    let (emitter, _events) = recording_emitter();
    let lock = tokio::sync::Mutex::new(());
    let mut steps = RecordingProjectSteps {
        native_builds: Some(NativeBuilds {
            garage: false,
            ..NativeBuilds::all_served()
        }),
        intent_read_while_asked: Some((&pool, project.id.clone())),
        ..RecordingProjectSteps::default()
    };

    switch_project(
        &ModeHandles {
            podman: &podman,
            unit_paths: &unit_paths,
            pool: &pool,
            emitter: &emitter,
            mode_switch_lock: &lock,
            platform: Platform::MACOS_ARM64,
        },
        &project.id,
        ProjectTarget::Container(true),
        &mut steps,
    )
    .await
    .expect("the gesture succeeds");

    // The probe can outlast the process. An ON intent already durable
    // by then would have the next launch start the pod without the
    // member, no token written yet: the intent follows the answer.
    assert_eq!(steps.born_on_while_asked, Some(false));
    assert_eq!(
        steps.asked,
        [crate::domain::services::mode::native_plan::SharedUse {
            typesense: false,
            garage: true,
        }],
        "one question, about the one service the project uses"
    );
    let words = |call: &PodmanCall| match call {
        PodmanCall::Ssh { command, .. } => command.join(" "),
        other => panic!("unexpected {other:?}"),
    };
    let calls = podman.calls();
    assert_eq!(calls.len(), 16);
    assert_eq!(
        words(&calls[1]),
        format!(
            "podman image exists {}",
            crate::domain::units::catalog::garage_image().reference()
        )
    );
    assert_eq!(words(&calls[2]), "sh");
    assert!(
        calls[2]
            .script_var("VOLUME")
            .is_some_and(|volume| volume.starts_with("fadogen-storing-")),
        "the configuration is written into the member's volume: {:?}",
        calls[2].script()
    );
    assert!(
        matches!(&calls[3], PodmanCall::Ssh { stdin: Some(_), .. }),
        "the member is only deposited once its configuration is written"
    );
    assert_eq!(
        words(&calls[5]),
        "systemctl --user restart fadogen-storing-pod.service"
    );
    assert_eq!(
        words(&calls[6]),
        "systemctl --user is-active fadogen-storing-garage.service"
    );
    assert!(
        words(&calls[7]).ends_with("'status'"),
        "{}",
        words(&calls[7])
    );
    assert!(
        words(&calls[15]).contains("'bucket' 'allow'"),
        "{}",
        words(&calls[15])
    );
    // The deposit carried the member, and the pod is applied.
    assert!(
        unit_paths
            .reference_dir
            .join("fadogen-storing-garage.container")
            .exists()
    );
    assert!(projects::has_applied_marker(&unit_paths.reference_dir, "storing").unwrap());

    // The member is now deposited: the next gesture asks nothing, and
    // keeps it whatever the platform would have answered.
    let podman = ScriptedPodman::new()
        .ssh_output(ok_ssh())
        .ssh_output(ok_ssh())
        .ssh_output(ok_ssh())
        .ssh_output(ok_ssh())
        .ssh_output(ok_ssh())
        .ssh_output(ok_ssh())
        .ssh_output(active())
        .ssh_output(status())
        .ssh_output(status())
        .ssh_output(ok_ssh())
        .ssh_output(ok_ssh())
        .ssh_output(ok_ssh())
        .ssh_output(ok_ssh())
        .ssh_output(ok_ssh())
        .ssh_output(ok_ssh())
        .ssh_output(ok_ssh());
    let mut steps = RecordingProjectSteps::default();
    switch_project(
        &ModeHandles {
            podman: &podman,
            unit_paths: &unit_paths,
            pool: &pool,
            emitter: &emitter,
            mode_switch_lock: &lock,
            platform: Platform::MACOS_ARM64,
        },
        &project.id,
        ProjectTarget::Container(true),
        &mut steps,
    )
    .await
    .expect("the gesture succeeds");
    assert!(steps.asked.is_empty(), "{:?}", steps.asked);
    assert!(
        podman
            .calls()
            .iter()
            .any(|call| words(call).contains("/garage")),
        "the deposited member is still driven"
    );
}

#[test]
fn only_the_developers_own_switch_on_asks_the_platform() {
    // The internal redeposits loop over every project, and a probe per
    // project behind an offline host would queue ten seconds each. A
    // pod switched off, or a project leaving for the native side, gains
    // no member.
    assert!(ProjectTarget::Container(true).asks_the_platform());
    // A birth asks nothing either: it carries what its creation read.
    let birth = ProjectTarget::at_birth(DevMode::Container, None, NativeBuilds::all_served())
        .expect("a birth gesture");
    assert!(!birth.asks_the_platform());
    assert!(!ProjectTarget::Container(false).asks_the_platform());
    assert!(!ProjectTarget::ContainerRecorded.asks_the_platform());
    assert!(!ProjectTarget::Native.asks_the_platform());
}
