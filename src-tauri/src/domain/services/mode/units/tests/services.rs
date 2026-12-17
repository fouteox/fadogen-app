use super::*;

#[tokio::test]
async fn start_services_groups_every_service_into_one_call() {
    // The switch used to pay one `podman machine ssh` per started
    // service; `systemctl` takes them all at once, like the stop path
    // always did (issue #58).
    let podman = ScriptedPodman::new().ssh_output(ok_output(""));

    start_services(
        &podman,
        &[
            "fadogen-alpha-pod.service".into(),
            "fadogen-beta-pod.service".into(),
        ],
    )
    .await
    .expect("the grouped start succeeds");

    assert_eq!(
        podman.calls(),
        vec![PodmanCall::ssh(&[
            "systemctl",
            "--user",
            "start",
            "fadogen-alpha-pod.service",
            "fadogen-beta-pod.service",
        ])]
    );
}

#[tokio::test]
async fn a_failed_grouped_start_attributes_per_service_through_is_active() {
    // The grouped exit code only says that not everything started: one
    // grouped `is-active` afterwards names the services that actually
    // failed, so the per-service error map stays exactly as precise as
    // the one-ssh-per-service path was (issue #58).
    let podman = ScriptedPodman::new()
        .ssh_output(failed_output("alpha exploded"))
        .ssh_output(CommandOutput {
            code: Some(3),
            stdout: "inactive\nactive\n".into(),
            stderr: String::new(),
        });

    let services = [
        "fadogen-alpha-pod.service".to_string(),
        "fadogen-beta-pod.service".to_string(),
    ];
    let outcomes = drive_services_attributed(&podman, "start", &services)
        .await
        .expect("only a broken boundary aborts");

    assert!(matches!(
        &outcomes[0],
        Err(ServiceError::UnitFailed { name, detail })
            if name == "fadogen-alpha-pod.service" && detail.contains("exploded")
    ));
    assert!(outcomes[1].is_ok());
    assert_eq!(
        podman.calls(),
        vec![
            PodmanCall::ssh(&[
                "systemctl",
                "--user",
                "start",
                "fadogen-alpha-pod.service",
                "fadogen-beta-pod.service",
            ]),
            PodmanCall::ssh(&[
                "systemctl",
                "--user",
                "is-active",
                "fadogen-alpha-pod.service",
                "fadogen-beta-pod.service",
            ]),
        ]
    );
}

#[tokio::test]
async fn start_services_surfaces_the_first_attributed_failure() {
    let podman = ScriptedPodman::new()
        .ssh_output(failed_output("alpha exploded"))
        .ssh_output(CommandOutput {
            code: Some(3),
            stdout: "inactive\nactive\n".into(),
            stderr: String::new(),
        });

    let err = start_services(
        &podman,
        &[
            "fadogen-alpha-pod.service".into(),
            "fadogen-beta-pod.service".into(),
        ],
    )
    .await
    .expect_err("first failure surfaces");

    assert!(matches!(
        err,
        ServiceError::UnitFailed { name, detail }
            if name == "fadogen-alpha-pod.service" && detail.contains("exploded")
    ));
}

#[tokio::test]
async fn a_bucket_larger_than_the_systemctl_limit_is_chunked() {
    // The grouped argv travels through the local `podman machine ssh`
    // process arguments: an unbounded service list could hit the exec
    // limit, so each invocation carries a bounded chunk.
    let podman = ScriptedPodman::new()
        .ssh_output(ok_output(""))
        .ssh_output(ok_output(""));

    let services = [
        "fadogen-alpha-pod.service".to_string(),
        "fadogen-beta-pod.service".to_string(),
        "fadogen-gamma-pod.service".to_string(),
    ];
    let outcomes = drive_services_chunked(&podman, "start", &services, 2)
        .await
        .expect("both chunks succeed");

    assert!(outcomes.iter().all(std::result::Result::is_ok));
    assert_eq!(
        podman.calls(),
        vec![
            PodmanCall::ssh(&[
                "systemctl",
                "--user",
                "start",
                "fadogen-alpha-pod.service",
                "fadogen-beta-pod.service",
            ]),
            PodmanCall::ssh(&["systemctl", "--user", "start", "fadogen-gamma-pod.service"]),
        ]
    );
}

#[tokio::test]
async fn a_failed_single_start_needs_no_attribution_probe() {
    // With one service the failing exit already names the culprit: the
    // extra `is-active` round trip would buy nothing.
    let podman = ScriptedPodman::new().ssh_output(failed_output("alpha exploded"));

    let err = start_services(&podman, &["fadogen-alpha-pod.service".into()])
        .await
        .expect_err("the failure surfaces");

    assert!(matches!(
        err,
        ServiceError::UnitFailed { name, detail }
            if name == "fadogen-alpha-pod.service" && detail.contains("exploded")
    ));
    assert_eq!(podman.calls().len(), 1);
}

#[tokio::test]
async fn an_unattributable_grouped_failure_marks_every_service_failed() {
    // The attribution probe answered garbage (fewer lines than
    // services): no service is confirmed, so none may advance durable
    // state, every one reads failed, fail-closed.
    let podman = ScriptedPodman::new()
        .ssh_output(failed_output("alpha exploded"))
        .ssh_output(CommandOutput {
            code: Some(1),
            stdout: String::new(),
            stderr: "Failed to connect to bus".into(),
        });

    let services = [
        "fadogen-alpha-pod.service".to_string(),
        "fadogen-beta-pod.service".to_string(),
    ];
    let outcomes = drive_services_attributed(&podman, "start", &services)
        .await
        .expect("only a broken boundary aborts");

    assert!(outcomes.iter().all(std::result::Result::is_err));
}

#[tokio::test]
async fn a_failed_grouped_restart_re_drives_each_service_alone() {
    // `restart` recycles onto a NEW configuration, and `is-active`
    // cannot tell a completed recycle from a canceled job that left the
    // old container running: an active-but-unrecycled pod read as
    // confirmed would advance its applied marker and lose the
    // reconciliation for good. Each service is re-driven alone instead,
    // its own exit code authoritative.
    let podman = ScriptedPodman::new()
        .ssh_output(failed_output("alpha exploded"))
        .ssh_output(failed_output("alpha exploded again"))
        .ssh_output(ok_output(""));

    let services = [
        "fadogen-alpha-pod.service".to_string(),
        "fadogen-beta-pod.service".to_string(),
    ];
    let outcomes = drive_services_attributed(&podman, "restart", &services)
        .await
        .expect("only a broken boundary aborts");

    assert!(matches!(
        &outcomes[0],
        Err(ServiceError::UnitFailed { name, detail })
            if name == "fadogen-alpha-pod.service" && detail.contains("exploded again")
    ));
    assert!(outcomes[1].is_ok());
    assert_eq!(
        podman.calls(),
        vec![
            PodmanCall::ssh(&[
                "systemctl",
                "--user",
                "restart",
                "fadogen-alpha-pod.service",
                "fadogen-beta-pod.service",
            ]),
            PodmanCall::ssh(&[
                "systemctl",
                "--user",
                "restart",
                "fadogen-alpha-pod.service"
            ]),
            PodmanCall::ssh(&["systemctl", "--user", "restart", "fadogen-beta-pod.service"]),
        ]
    );
}

#[tokio::test]
async fn a_failed_grouped_try_restart_re_drives_each_service_alone() {
    // Same conservatism as the grouped restart: a per-service
    // `try-restart` still checks activity at the moment of the gesture,
    // so nothing is revived against its desired state.
    let podman = ScriptedPodman::new()
        .ssh_output(failed_output("beta exploded"))
        .ssh_output(ok_output(""))
        .ssh_output(failed_output("beta exploded again"));

    let services = [
        "fadogen-alpha-pod.service".to_string(),
        "fadogen-beta-pod.service".to_string(),
    ];
    let outcomes = drive_services_attributed(&podman, "try-restart", &services)
        .await
        .expect("only a broken boundary aborts");

    assert!(outcomes[0].is_ok());
    assert!(matches!(
        &outcomes[1],
        Err(ServiceError::UnitFailed { name, .. }) if name == "fadogen-beta-pod.service"
    ));
    assert_eq!(
        podman.calls()[1],
        PodmanCall::ssh(&[
            "systemctl",
            "--user",
            "try-restart",
            "fadogen-alpha-pod.service",
        ])
    );
}
