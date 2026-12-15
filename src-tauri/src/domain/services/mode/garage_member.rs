//! The Garage member of a project pod, on a platform with no native Garage
//! (ADR 0025): its configuration, written before the pod starts, and the
//! initialization of its cluster, run once the member is up.
//!
//! The image holds the `garage` binary and nothing else. The configuration
//! therefore reaches its volume through a throwaway container of the
//! project's own PHP image, the file on its standard input and published by
//! a rename. The cluster is
//! initialized by the sequence the native installation runs, through
//! `podman exec` in the member.

use sha2::{Digest, Sha256};

use super::machine;
use super::member_wait::{self, Settled, Unsettled};
use super::projects::ProjectPod;
use crate::domain::services::error::{Result, ServiceError};
use crate::domain::services::garage::buckets::ensure_bucket_with;
use crate::domain::services::garage::config::render_config;
use crate::domain::services::garage::initializer::{CliOutput, GarageCli, initialize_cluster_with};
use crate::domain::units::catalog::{
    self, GARAGE_MEMBER_CONFIG_DIR, GARAGE_MEMBER_CONFIG_PATH, GARAGE_MEMBER_DATA_DIR,
    GARAGE_MEMBER_META_DIR, GARAGE_MEMBER_S3_PORT,
};
use crate::infra::podman::PodmanPort;
use crate::shared::shell::{Script, shell_quote};

/// The RPC secret of a project's single node: 32 bytes in hexadecimal, as
/// Garage requires. Derived from the project's identity and not drawn, so
/// the file a later gesture writes is the one the running server read, and
/// the CLI of the member keeps authenticating to it. It guards nothing: the
/// node listens on the loopback of its pod alone, under S3 credentials that
/// are constants of every installation.
fn rpc_secret(pod: &ProjectPod) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"fadogen-garage-member-rpc:");
    hasher.update(pod.project_id.as_bytes());
    hex::encode(hasher.finalize())
}

/// The `garage.toml` of the member, the template of the native installation
/// on the paths and the port of the member.
fn member_config(pod: &ProjectPod) -> Result<String> {
    render_config(
        GARAGE_MEMBER_META_DIR,
        GARAGE_MEMBER_DATA_DIR,
        GARAGE_MEMBER_S3_PORT,
        &rpc_secret(pod),
    )
}

/// Writes the member's configuration into its volume, before the pod that
/// reads it starts. Nothing for a pod without a Garage member. Podman
/// creates the named volume when it does not exist, and the volume's own
/// service, which creates with `--ignore`, finds it there.
///
/// The file is published by a rename: written in place, a write cut short
/// would leave a living member a truncated configuration that no launch
/// rewrites. The PHP image has the shell the Garage one lacks.
///
/// As root of the throwaway container: the volume's directory belongs to
/// root, and the PHP image runs as an unprivileged user by default. Its
/// image is the one the gesture just made present.
pub async fn write_config(podman: &impl PodmanPort, pod: &ProjectPod) -> Result<()> {
    if pod.garage_member.is_none() {
        return Ok(());
    }
    let config = member_config(pod)?;
    // The configuration and every word of the command are variables of the
    // script the port runs. The throwaway container's own shell reads the
    // file's path as its first argument and the file on its standard input:
    // neither is ever read as code.
    let mut script = Script::new();
    script
        .var("CONFIG", &config)?
        .var(
            "VOLUME",
            format!(
                "{}:{GARAGE_MEMBER_CONFIG_DIR}",
                catalog::project_garage_config_volume_name(&pod.slug, &pod.volume_key)
            ),
        )?
        .var("IMAGE", pod.image.reference())?
        .var("CONFIG_PATH", GARAGE_MEMBER_CONFIG_PATH)?
        .line(
            "printf '%s' \"$CONFIG\" | podman run --rm -i --user 0:0 --volume \"$VOLUME\" \
             --entrypoint sh \"$IMAGE\" -c 'cat > \"$1.tmp\" && mv \"$1.tmp\" \"$1\"' sh \
             \"$CONFIG_PATH\"",
        );
    let output = podman
        .run_script(&script)
        .await
        .map_err(machine::unavailable)?;
    if output.success() {
        Ok(())
    } else {
        Err(failure(
            pod,
            &format!(
                "the Garage configuration was not written: {}",
                output.stderr.trim()
            ),
        ))
    }
}

/// [`write_config`] for every switched-on pod of a bulk pass, the launch and
/// the dashboard reconciliation. Returns the pods whose file could not be
/// written, by slug, each with its failure: the pass holds their deposit
/// back and goes on with the others, a project is refused alone (ADR 0025).
pub async fn write_configs(
    podman: &impl PodmanPort,
    pods: &[ProjectPod],
) -> Vec<(String, ServiceError)> {
    let mut unconfigured = Vec::new();
    for pod in pods.iter().filter(|pod| pod.enabled) {
        if let Err(failure) = write_config(podman, pod).await {
            unconfigured.push((pod.slug.clone(), failure));
        }
    }
    unconfigured
}

/// The `garage` CLI of a member, through `podman exec`. Every word is
/// shell-quoted: the channel's shell re-splits the command, and a bucket
/// name comes from the project's `.env`.
struct MemberCli<'a, P: PodmanPort> {
    podman: &'a P,
    container: String,
}

impl<P: PodmanPort> GarageCli for MemberCli<'_, P> {
    async fn run(&self, args: &[&str]) -> Result<CliOutput> {
        let quoted: Vec<String> = args.iter().map(|arg| shell_quote(arg)).collect();
        let mut command = vec!["/garage", "-c", GARAGE_MEMBER_CONFIG_PATH];
        command.extend(quoted.iter().map(String::as_str));
        let output = self
            .podman
            .exec(&self.container, &command)
            .await
            .map_err(machine::unavailable)?;
        Ok(CliOutput {
            success: output.success(),
            stdout: output.stdout,
            stderr: output.stderr,
        })
    }
}

/// What [`finish`] left behind it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Finished {
    /// Nothing is owed any more: the cluster is initialized and the bucket
    /// provisioned, or the pod has no Garage member to initialize, or it is
    /// switched off and the gesture that switches it on comes back here.
    Settled,
    /// The member was stopped by hand: nothing ran, and nothing may be
    /// recorded as applied, or a bucket the `.env` renamed meanwhile would
    /// never be created once the member starts again.
    Pending,
}

/// Initializes the cluster of the pod's Garage member and provisions the
/// project's bucket, once the member is up. Every step tolerates a node
/// that already went through it, so this runs at every gesture and every
/// launch.
///
/// The gesture drives the pod's service alone and its members start behind
/// it: the member is waited for first, within the start timeout its own
/// Unit writes, like the database member (issue #203).
pub async fn finish(podman: &impl PodmanPort, pod: &ProjectPod) -> Result<Finished> {
    let Some(garage) = &pod.garage_member else {
        return Ok(Finished::Settled);
    };
    if !pod.enabled {
        return Ok(Finished::Settled);
    }
    let container = catalog::project_garage_container_name(&pod.slug);
    let service = format!("{container}.service");
    match member_wait::settled(podman, &service, pod.garage_start_timeout()).await {
        Ok(Settled::Active) => {}
        // A member stopped by hand is left alone, like the database's, and
        // like it keeps the pod's old marker.
        Ok(Settled::Inactive) => return Ok(Finished::Pending),
        Ok(Settled::Failed) => {
            return Err(failure(pod, "Garage member failed before initialization"));
        }
        Err(Unsettled::Unobserved) => {
            return Err(failure(pod, "Garage activity could not be observed"));
        }
        Err(Unsettled::TimedOut(bound)) => {
            return Err(failure(
                pod,
                &Unsettled::still_activating("Garage member", bound),
            ));
        }
        Err(Unsettled::Indeterminate) => {
            return Err(failure(pod, "Garage activity is indeterminate"));
        }
    }
    let cli = MemberCli { podman, container };
    initialize_cluster_with(&cli).await?;
    if let Some(bucket) = &garage.bucket {
        ensure_bucket_with(&cli, bucket).await?;
    }
    Ok(Finished::Settled)
}

fn failure(pod: &ProjectPod, detail: &str) -> ServiceError {
    ServiceError::UnitFailed {
        name: pod.pod_service(),
        detail: detail.into(),
    }
}

#[cfg(test)]
mod tests {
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

    #[cfg(unix)]
    #[tokio::test]
    async fn the_configuration_reaches_its_volume_through_the_php_image() {
        // The Garage image has no shell to write a file with: a throwaway
        // container of the image the gesture just pulled takes the file on
        // its standard input, as root, the volume's directory being root's,
        // and publishes it by a rename, never a half-written file.
        let podman = ScriptedPodman::new().ssh_output(ok());
        let pod = pod(garage(Some("myapp")));
        write_config(&podman, &pod).await.unwrap();

        let calls = podman.calls();
        let [call @ PodmanCall::Ssh { command, .. }] = calls.as_slice() else {
            panic!("one command, got {calls:?}");
        };
        assert_eq!(command, &["sh"]);
        let replayed = replay_podman(&call.script().expect("the write is a script"));
        assert_eq!(
            replayed.args,
            [
                "run",
                "--rm",
                "-i",
                "--user",
                "0:0",
                "--volume",
                "fadogen-myapp-a1b2c3d4-garageconfig-data:/etc/garage",
                "--entrypoint",
                "sh",
                "docker.io/serversideup/php:8.4.28-frankenphp-v5.2.4",
                "-c",
                "cat > \"$1.tmp\" && mv \"$1.tmp\" \"$1\"",
                "sh",
                "/etc/garage/garage.toml",
            ]
        );
        assert_eq!(
            replayed.stdin,
            member_config(&pod).unwrap().as_bytes(),
            "the file travels on stdin byte for byte"
        );
        let config = String::from_utf8(replayed.stdin).unwrap();
        for line in [
            "metadata_dir = \"/var/lib/garage/meta\"",
            "data_dir = \"/var/lib/garage/data\"",
            "rpc_bind_addr = \"127.0.0.1:3901\"",
            "api_bind_addr = \"127.0.0.1:3900\"",
            "api_bind_addr = \"127.0.0.1:3903\"",
        ] {
            assert!(config.contains(line), "{line} missing from:\n{config}");
        }
    }

    #[test]
    fn the_configuration_is_the_same_at_every_gesture() {
        // A secret drawn at each write would part the file from the server
        // that read the previous one, and the member's CLI with it.
        let pod = pod(garage(None));
        assert_eq!(member_config(&pod).unwrap(), member_config(&pod).unwrap());
        let secret = rpc_secret(&pod);
        assert_eq!(secret.len(), 64);
        assert!(secret.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[tokio::test]
    async fn a_bulk_pass_writes_every_switched_on_member_and_names_the_refused() {
        // A Machine recreated since the last gesture lost the volume while
        // the reference copies still name the member: the launch and the
        // dashboard reconciliation write the file too, pod by pod.
        let mut off = pod(garage(None));
        off.slug = "off".into();
        off.enabled = false;
        let mut refused = pod(garage(None));
        refused.slug = "refused".into();
        let pods = [pod(garage(None)), pod(None), off, refused];
        let podman = ScriptedPodman::new().ssh_output(ok()).ssh_output(output(
            125,
            "",
            "no space left on device",
        ));

        let unconfigured = write_configs(&podman, &pods).await;

        assert_eq!(podman.calls().len(), 2, "one write per switched-on member");
        let slugs: Vec<&str> = unconfigured.iter().map(|(slug, _)| slug.as_str()).collect();
        assert_eq!(slugs, ["refused"]);
    }

    #[tokio::test]
    async fn a_refused_configuration_write_fails_the_gesture() {
        let podman = ScriptedPodman::new().ssh_output(output(125, "", "no such image"));
        let failure = write_config(&podman, &pod(garage(None))).await.unwrap_err();
        assert!(failure.to_string().contains("no such image"), "{failure}");
    }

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
}
