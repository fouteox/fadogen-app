use super::*;

fn pod_services() -> Vec<String> {
    vec![
        "fadogen-blog-pod.service".to_string(),
        "fadogen-shop-pod.service".to_string(),
    ]
}

#[tokio::test]
async fn a_network_holding_the_rendered_options_is_left_alone() {
    let podman = ScriptedPodman::new().ssh_output(ok_output(
        r#"[{"name": "fadogen", "options": {"isolate": "strict"}}]"#,
    ));

    let stopped =
        remove_diverging_network(&podman, &catalog::fadogen_network(), &pod_services()).await;

    assert!(stopped.pods_to_start.is_empty());
    assert!(stopped.failure.is_none());
    assert_eq!(
        podman.calls(),
        vec![PodmanCall::ssh(&[
            "podman", "network", "inspect", "fadogen"
        ])]
    );
}

#[tokio::test]
async fn an_absent_network_is_left_to_its_generated_service() {
    let podman = ScriptedPodman::new().ssh_output(CommandOutput {
        code: Some(125),
        stdout: "[]\n".into(),
        stderr: "Error: network fadogen: network not found\n".into(),
    });

    let stopped =
        remove_diverging_network(&podman, &catalog::fadogen_network(), &pod_services()).await;

    assert!(stopped.pods_to_start.is_empty());
    assert!(stopped.failure.is_none());
    assert_eq!(podman.calls().len(), 1);
}

#[tokio::test]
async fn a_diverging_network_is_removed_once_its_running_pods_are_stopped() {
    // The network Podman 6 created before the option was rendered: no
    // `options` key at all. The blog pod runs, the shop pod is off.
    let podman = ScriptedPodman::new()
        .ssh_output(ok_output(r#"[{"name": "fadogen", "driver": "bridge"}]"#))
        .ssh_output(CommandOutput {
            code: Some(3),
            stdout: "active\ninactive\n".into(),
            stderr: String::new(),
        })
        .ssh_output(ok_output("")) // stop
        .ssh_output(ok_output("")); // network rm

    let stopped =
        remove_diverging_network(&podman, &catalog::fadogen_network(), &pod_services()).await;

    // Only the pod that ran is owed a start: the app never starts a pod
    // that was off (ADR 0017).
    assert_eq!(
        stopped.pods_to_start,
        vec!["fadogen-blog-pod.service".to_string()]
    );
    assert!(stopped.failure.is_none());
    assert_eq!(
        podman.calls(),
        vec![
            PodmanCall::ssh(&["podman", "network", "inspect", "fadogen"]),
            PodmanCall::ssh(&[
                "systemctl",
                "--user",
                "is-active",
                "fadogen-blog-pod.service",
                "fadogen-shop-pod.service",
            ]),
            // Pods first, then the service of the network (ADR 0013).
            PodmanCall::ssh(&[
                "systemctl",
                "--user",
                "stop",
                "fadogen-blog-pod.service",
                "fadogen-network.service",
            ]),
            PodmanCall::ssh(&["podman", "network", "rm", "fadogen"]),
        ]
    );
}

#[tokio::test]
async fn a_refused_stop_keeps_the_network_and_still_owes_the_pods_a_start() {
    let podman = ScriptedPodman::new()
        .ssh_output(ok_output(r#"[{"name": "fadogen"}]"#))
        .ssh_output(ok_output("active\nactive\n"))
        .ssh_output(CommandOutput {
            code: Some(1),
            stdout: String::new(),
            stderr: "Job for fadogen-shop-pod.service canceled.".into(),
        });

    let stopped =
        remove_diverging_network(&podman, &catalog::fadogen_network(), &pod_services()).await;

    // No removal under a pod that may still run, and a stop that went
    // halfway may have taken the other pod down.
    assert_eq!(podman.calls().len(), 3);
    assert!(matches!(
        stopped.failure,
        Some(ServiceError::UnitFailed { .. })
    ));
    assert_eq!(stopped.pods_to_start, pod_services());
}

#[tokio::test]
async fn a_refused_removal_surfaces_and_still_owes_the_pods_a_start() {
    let podman = ScriptedPodman::new()
        .ssh_output(ok_output(r#"[{"name": "fadogen"}]"#))
        .ssh_output(ok_output("active\nactive\n"))
        .ssh_output(ok_output(""))
        .ssh_output(CommandOutput {
            code: Some(2),
            stdout: String::new(),
            stderr: "Error: \"fadogen\" has associated containers with it.".into(),
        });

    let stopped =
        remove_diverging_network(&podman, &catalog::fadogen_network(), &pod_services()).await;

    assert!(stopped.failure.is_some());
    assert_eq!(stopped.pods_to_start, pod_services());
}

#[test]
fn delivered_units_carry_the_static_catalog() {
    let names: Vec<String> = delivered_units_on(Channel::Machine)
        .iter()
        .map(Quadlet::file_name)
        .collect();
    assert_eq!(names, ["fadogen.network"]);
}

#[test]
fn a_local_host_is_delivered_no_shared_network() {
    // Its pods map the host loopback with pasta and join no bridge, so
    // no stop, observation or log allowlist names the network there
    // (ADR 0025).
    assert!(delivered_units_on(Channel::Local).is_empty());
}

#[tokio::test]
async fn a_local_host_has_no_shared_network_to_reconcile() {
    // Nothing of Fadogen joins a `fadogen` network there. One the user
    // holds, a container of their own attached, would refuse its
    // removal at every launch: it is neither inspected nor removed.
    let podman = ScriptedPodman::on(Channel::Local);

    let outcome = reconcile_shared_network(&podman, &pod_services()).await;

    assert!(outcome.pods_to_start.is_empty());
    assert!(outcome.failure.is_none());
    assert_eq!(podman.calls(), vec![]);
}

#[tokio::test]
async fn the_machine_reconciles_the_shared_network() {
    let podman = ScriptedPodman::new()
        .ssh_output(ok_output(r#"[{"name": "fadogen"}]"#))
        .ssh_output(ok_output("inactive\ninactive\n"))
        .ssh_output(ok_output(""))
        .ssh_output(ok_output(""));

    let outcome = reconcile_shared_network(&podman, &pod_services()).await;

    assert!(outcome.failure.is_none());
    let calls = podman.calls();
    assert_eq!(
        calls.first(),
        Some(&PodmanCall::ssh(&[
            "podman", "network", "inspect", "fadogen"
        ]))
    );
    assert_eq!(
        calls.last(),
        Some(&PodmanCall::ssh(&["podman", "network", "rm", "fadogen"]))
    );
}
