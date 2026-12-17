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
mod tests;
