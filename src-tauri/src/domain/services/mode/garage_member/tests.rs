use std::path::PathBuf;

use super::*;
use crate::domain::services::php::model::PhpConfig;
use crate::domain::units::catalog::ProjectGarage;
use crate::infra::podman::CommandOutput;
#[cfg(unix)]
use crate::infra::podman::fake::replay_podman;
use crate::infra::podman::fake::{PodmanCall, ScriptedPodman};

const CONTAINER: &str = "fadogen-myapp-garage";
const NODE_ID: &str = "563e1ac825ee3323";

fn pod(garage: Option<ProjectGarage>) -> ProjectPod {
    ProjectPod {
        project_id: "a1b2c3d4-0000".into(),
        replayed_off: false,
        slug: "myapp".into(),
        path: PathBuf::from("/tmp/myapp"),
        mount: crate::domain::services::mode::projects::ProjectMount::resolve(
            crate::domain::services::mode::engine::Platform::MACOS_ARM64,
            std::path::Path::new("/tmp/myapp"),
            std::path::Path::new("/tmp/myapp/public"),
        )
        .unwrap(),
        server: crate::domain::projects::server::ProjectServer::Php,
        php_config: PhpConfig::default(),
        image: catalog::frankenphp_image("8.4").expect("PHP 8.4 image"),
        container_port: 20001,
        enabled: true,
        octane: false,
        volume_key: "a1b2c3d4".into(),
        database: None,
        schema_connection: None,
        cache: None,
        typesense: false,
        typesense_member: None,
        s3_endpoint: None,
        garage_member: garage,
        reverb: None,
    }
}

fn garage(bucket: Option<&str>) -> Option<ProjectGarage> {
    Some(ProjectGarage {
        image: catalog::garage_image(),
        bucket: bucket.map(str::to_string),
    })
}

fn output(code: i32, stdout: &str, stderr: &str) -> CommandOutput {
    CommandOutput {
        code: Some(code),
        stdout: stdout.into(),
        stderr: stderr.into(),
    }
}

fn ok() -> CommandOutput {
    output(0, "", "")
}

/// `garage status` of a node with no role yet, as the image prints it.
fn status() -> CommandOutput {
    output(
        0,
        &format!(
            "==== HEALTHY NODES ====\nID  Hostname  Address  Tags  Zone  Capacity\n\
             {NODE_ID}  myapp  127.0.0.1:3901  NO ROLE ASSIGNED\n"
        ),
        "",
    )
}

/// The exec of one CLI command in the member, as the port records it.
fn cli(args: &[&str]) -> PodmanCall {
    let mut command = vec![
        "podman",
        "exec",
        CONTAINER,
        "/garage",
        "-c",
        "/etc/garage/garage.toml",
    ];
    let quoted: Vec<String> = args.iter().map(|arg| shell_quote(arg)).collect();
    command.extend(quoted.iter().map(String::as_str));
    PodmanCall::ssh(&command)
}

fn is_active() -> PodmanCall {
    PodmanCall::ssh(&[
        "systemctl",
        "--user",
        "is-active",
        "fadogen-myapp-garage.service",
    ])
}

#[tokio::test]
async fn a_pod_without_the_member_runs_nothing() {
    let podman = ScriptedPodman::new();
    write_config(&podman, &pod(None)).await.unwrap();
    assert_eq!(
        finish(&podman, &pod(None)).await.unwrap(),
        Finished::Settled
    );
    assert!(podman.calls().is_empty());
}

mod configuration;

#[tokio::test(start_paused = true)]
async fn the_member_is_waited_for_then_initialized_in_the_native_order() {
    let podman = ScriptedPodman::new()
        // The member starts behind the pod's service (issue #203).
        .ssh_output(output(3, "activating\n", ""))
        .ssh_output(output(0, "active\n", ""))
        // Ready, then its node id.
        .ssh_output(status())
        .ssh_output(status())
        .ssh_output(ok())
        .ssh_output(output(
            0,
            "To enact the staged role changes, type:\n\n    garage layout apply --version 1\n",
            "",
        ))
        .ssh_output(ok())
        .ssh_output(ok())
        .ssh_output(ok())
        .ssh_output(ok())
        .ssh_output(ok());

    finish(&podman, &pod(garage(Some("myapp")))).await.unwrap();

    assert_eq!(
        podman.calls(),
        vec![
            is_active(),
            is_active(),
            cli(&["status"]),
            cli(&["status"]),
            cli(&["layout", "assign", "-z", "dc1", "-c", "1G", NODE_ID]),
            cli(&["layout", "show"]),
            cli(&["layout", "apply", "--version", "1"]),
            cli(&[
                "key",
                "import",
                "--yes",
                "-n",
                "fadogen-garage-key",
                crate::domain::services::garage::model::GARAGE_ACCESS_KEY_ID,
                crate::domain::services::garage::model::GARAGE_SECRET_ACCESS_KEY,
            ]),
            cli(&["key", "allow", "--create-bucket", "fadogen-garage-key"]),
            cli(&["bucket", "create", "myapp"]),
            cli(&[
                "bucket",
                "allow",
                "--read",
                "--write",
                "--owner",
                "myapp",
                "--key",
                "fadogen-garage-key",
            ]),
        ]
    );
}

#[tokio::test]
async fn a_node_already_initialized_goes_through_the_sequence_again() {
    // Every refusal below is the answer of a node that already went
    // through the step: the sequence runs at every gesture and launch.
    // Such a node stages no layout change, so nothing is applied
    // (issue #494).
    let podman = ScriptedPodman::new()
        .ssh_output(output(0, "active\n", ""))
        .ssh_output(status())
        .ssh_output(status())
        .ssh_output(output(1, "", "Error: node already has a role"))
        .ssh_output(output(
            0,
            "==== CURRENT CLUSTER LAYOUT ====\n\nCurrent cluster layout version: 1\n",
            "",
        ))
        .ssh_output(output(1, "", "Error: key already exists"))
        .ssh_output(ok())
        .ssh_output(output(1, "", "Error: bucket already exists"))
        .ssh_output(ok())
        .ssh_output(ok());

    finish(&podman, &pod(garage(Some("myapp")))).await.unwrap();

    let calls = podman.calls();
    assert_eq!(calls.len(), 10);
    assert!(
        !calls.contains(&cli(&["layout", "apply", "--version", "1"])),
        "{calls:?}"
    );
    assert_eq!(calls[7], cli(&["bucket", "create", "myapp"]));
    assert_eq!(calls[8], cli(&["bucket", "info", "myapp"]));
}

#[tokio::test]
async fn a_bucket_name_never_reaches_the_shell_unquoted() {
    let podman = ScriptedPodman::new()
        .ssh_output(output(0, "active\n", ""))
        .ssh_output(status())
        .ssh_output(status())
        .ssh_output(ok())
        .ssh_output(output(0, "    garage layout apply --version 1\n", ""))
        .ssh_output(ok())
        .ssh_output(ok())
        .ssh_output(ok())
        .ssh_output(ok())
        .ssh_output(ok());

    finish(&podman, &pod(garage(Some("my app; rm -rf /"))))
        .await
        .unwrap();

    let PodmanCall::Ssh { command, .. } = &podman.calls()[8] else {
        panic!("an exec");
    };
    assert_eq!(command.last().unwrap(), "'my app; rm -rf /'");
}

#[tokio::test]
async fn a_member_stopped_by_hand_leaves_its_initialization_pending() {
    // Nothing ran, so nothing may be recorded as applied: a bucket the
    // `.env` renamed meanwhile is still to create at the next start.
    let podman = ScriptedPodman::new().ssh_output(output(3, "inactive\n", ""));
    assert_eq!(
        finish(&podman, &pod(garage(Some("myapp")))).await.unwrap(),
        Finished::Pending
    );
    // A pod that carries no member, or is switched off, owes nothing.
    let none = ScriptedPodman::new();
    assert_eq!(finish(&none, &pod(None)).await.unwrap(), Finished::Settled);
}

#[tokio::test]
async fn a_failed_member_is_not_initialized() {
    let podman = ScriptedPodman::new().ssh_output(output(3, "failed\n", ""));
    let failure = finish(&podman, &pod(garage(None))).await.unwrap_err();
    assert!(
        failure.to_string().contains("Garage member failed"),
        "{failure}"
    );
    assert_eq!(podman.calls(), vec![is_active()]);
}

#[tokio::test]
async fn a_pod_switched_off_is_not_initialized() {
    let podman = ScriptedPodman::new();
    let mut pod = pod(garage(None));
    pod.enabled = false;
    finish(&podman, &pod).await.unwrap();
    assert!(podman.calls().is_empty());
}
