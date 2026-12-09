//! Garage cluster initialization.
//!
//! After first start, Garage needs to be initialized:
//! 1. Get node ID from `garage status`
//! 2. Assign layout with `garage layout assign`
//! 3. Apply layout with `garage layout apply`
//! 4. Import the API key with `garage key import`
//! 5. Allow bucket creation with `garage key allow`
//!
//! The sequence is written once, against [`GarageCli`]: the native
//! installation runs it through its own binary, a project pod through
//! `podman exec` in its Garage member.

use super::model::{GARAGE_ACCESS_KEY_ID, GARAGE_KEY_NAME, GARAGE_SECRET_ACCESS_KEY};
use crate::domain::services::error::{Result, ServiceError};
use crate::infra::error::InfraError;
use crate::infra::{command::silent_async_cmd, paths};
use log::{debug, error, info};
use std::path::Path;
use std::time::Duration;
use tokio::time::sleep;

/// What one `garage` CLI invocation answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliOutput {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

/// Whatever runs the `garage` CLI against one node. `args` are the words
/// after the binary and its config, passed as they are.
pub trait GarageCli {
    async fn run(&self, args: &[&str]) -> Result<CliOutput>;
}

/// The CLI of a native installation: its own binary, pointed at its config.
pub struct NativeCli<'a> {
    pub binary_path: &'a Path,
    pub config_path: &'a Path,
}

impl GarageCli for NativeCli<'_> {
    async fn run(&self, args: &[&str]) -> Result<CliOutput> {
        let config_str = self
            .config_path
            .to_str()
            .ok_or_else(|| InfraError::Path("Non-UTF8 Garage config path".into()))?;
        let mut full_args = vec!["-c", config_str];
        full_args.extend(args);

        let output = silent_async_cmd(self.binary_path)
            .args(&full_args)
            .output()
            .await
            .map_err(|e| {
                ServiceError::InitFailed(format!("Failed to run garage {}: {}", args[0], e))
            })?;
        Ok(CliOutput {
            success: output.status.success(),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        })
    }
}

/// Initializes the cluster if not already done, then marks it in the database.
pub async fn ensure_initialized(pool: &sqlx::SqlitePool) -> Result<()> {
    initialize_cluster().await?;
    super::repository::mark_initialized(pool).await
}

/// Initializes the Garage cluster after first start, at the installation's
/// own paths.
pub async fn initialize_cluster() -> Result<()> {
    initialize_cluster_at(&paths::garage_binary_path()?, &paths::garage_config_path()?).await
}

/// Runs the initialization sequence against the node the given config
/// describes. The installation passes its own paths; a throwaway cluster
/// passes a temporary pair, which is what keeps the qualification off the
/// user's data.
pub async fn initialize_cluster_at(binary_path: &Path, config_path: &Path) -> Result<()> {
    initialize_cluster_with(&NativeCli {
        binary_path,
        config_path,
    })
    .await
}

/// The initialization sequence itself, against whatever node `cli` reaches.
/// Every step tolerates the answer of a node that already went through it,
/// so the sequence can run again at any time.
pub async fn initialize_cluster_with(cli: &impl GarageCli) -> Result<()> {
    wait_for_ready(cli).await?;

    info!("[Garage] Service is ready, initializing cluster...");

    let node_id = get_node_id(cli).await?;
    info!("[Garage] Node ID: {}", node_id);

    assign_layout(cli, &node_id).await?;
    apply_layout(cli).await?;
    import_api_key(cli).await?;
    allow_bucket_creation(cli).await?;

    info!("[Garage] Cluster initialization complete");
    Ok(())
}

/// Waits up to 10 seconds for Garage to be ready. The node is asked first,
/// so one already up costs no wait, and once more after each of the twenty
/// pauses, the last included: the window closes on an observation.
async fn wait_for_ready(cli: &impl GarageCli) -> Result<()> {
    for attempt in 0..=20 {
        if attempt > 0 {
            debug!("[Garage] Waiting for startup ({attempt}/20)...");
            sleep(Duration::from_millis(500)).await;
        }
        if let Ok(output) = cli.run(&["status"]).await
            && output.success
        {
            return Ok(());
        }
    }

    Err(ServiceError::InitFailed(
        "Garage did not become ready within 10 seconds".to_string(),
    ))
}

/// Assigns the node to a layout zone.
async fn assign_layout(cli: &impl GarageCli, node_id: &str) -> Result<()> {
    let output = cli
        .run(&["layout", "assign", "-z", "dc1", "-c", "1G", node_id])
        .await?;

    if !output.success {
        let stderr = &output.stderr;
        if !stderr.contains("already has a role") {
            error!("[Garage] Layout assign failed: {}", stderr);
            return Err(ServiceError::InitFailed(format!(
                "Layout assign failed: {}",
                stderr
            )));
        }
        debug!("[Garage] Node already assigned, continuing...");
    }
    Ok(())
}

/// Applies the layout change the node stages, if any. A node that already
/// holds its role stages nothing, even after `layout assign` with the same
/// zone and capacity, and Garage refuses to apply its current version again,
/// issue #494.
async fn apply_layout(cli: &impl GarageCli) -> Result<()> {
    let Some(version) = staged_layout_version(cli).await? else {
        debug!("[Garage] No staged layout change, the node already holds its role");
        return Ok(());
    };
    info!("[Garage] Applying layout version {}", version);

    let version_str = version.to_string();
    let output = cli
        .run(&["layout", "apply", "--version", &version_str])
        .await?;

    if !output.success {
        let stderr = &output.stderr;
        if !stderr.contains("this layout is already applied")
            && !stderr.contains("nothing to apply")
        {
            error!("[Garage] Layout apply failed: {}", stderr);
            return Err(ServiceError::InitFailed(format!(
                "Layout apply failed: {}",
                stderr
            )));
        }
    }
    Ok(())
}

/// Imports the fixed API key.
async fn import_api_key(cli: &impl GarageCli) -> Result<()> {
    info!("[Garage] Importing API key...");

    let output = cli
        .run(&[
            "key",
            "import",
            "--yes",
            "-n",
            GARAGE_KEY_NAME,
            GARAGE_ACCESS_KEY_ID,
            GARAGE_SECRET_ACCESS_KEY,
        ])
        .await?;

    if !output.success {
        let stderr = &output.stderr;
        if !stderr.contains("already exists") {
            error!("[Garage] Key import failed: {}", stderr);
            return Err(ServiceError::InitFailed(format!(
                "Key import failed: {}",
                stderr
            )));
        }
        debug!("[Garage] Key already exists, continuing...");
    }
    Ok(())
}

/// Allows bucket creation for the API key.
async fn allow_bucket_creation(cli: &impl GarageCli) -> Result<()> {
    info!("[Garage] Allowing bucket creation...");

    let output = cli
        .run(&["key", "allow", "--create-bucket", GARAGE_KEY_NAME])
        .await?;

    if !output.success {
        let stderr = &output.stderr;
        error!("[Garage] Key allow failed: {}", stderr);
        return Err(ServiceError::InitFailed(format!(
            "Key allow failed: {}",
            stderr
        )));
    }
    Ok(())
}

/// Gets the node ID from `garage status`.
async fn get_node_id(cli: &impl GarageCli) -> Result<String> {
    let output = cli.run(&["status"]).await?;

    if !output.success {
        let stderr = &output.stderr;
        return Err(ServiceError::InitFailed(format!(
            "garage status failed: {}",
            stderr
        )));
    }

    let stdout = &output.stdout;
    debug!("[Garage] Status output:\n{}", stdout);

    for line in stdout.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if let Some(&potential_id) = parts.first()
            && potential_id.len() >= 16
            && potential_id.chars().all(|c| c.is_ascii_hexdigit())
        {
            return Ok(potential_id.to_string());
        }
    }

    Err(ServiceError::InitFailed(
        "Could not find node ID in garage status output".to_string(),
    ))
}

/// The version `garage layout show` asks to apply the staged role changes
/// at, none when it stages nothing: Garage then prints only its current
/// layout version, and no `apply --version` line. An `apply --version` line
/// without a version this code reads is an error, never taken for a layout
/// with nothing staged.
async fn staged_layout_version(cli: &impl GarageCli) -> Result<Option<u32>> {
    let output = cli.run(&["layout", "show"]).await?;

    if !output.success {
        let stderr = &output.stderr;
        return Err(ServiceError::InitFailed(format!(
            "layout show failed: {}",
            stderr
        )));
    }

    let stdout = &output.stdout;
    debug!("[Garage] Layout show output:\n{}", stdout);

    let Some(line) = stdout.lines().find(|line| line.contains("apply --version")) else {
        return Ok(None);
    };
    let parts: Vec<&str> = line.split_whitespace().collect();
    parts
        .iter()
        .position(|&p| p == "--version")
        .and_then(|idx| parts.get(idx + 1))
        .and_then(|v| v.parse::<u32>().ok())
        .map(Some)
        .ok_or_else(|| {
            ServiceError::InitFailed(format!(
                "layout show asks to apply a version it does not give: {}",
                line.trim()
            ))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    // What Garage v2.4.1 answers, recorded against `dxflrs/garage:v2.4.1`,
    // the image a pod's Garage member pins, with the sections the sequence
    // does not read cut short.
    const STATUS: &str = "\
==== HEALTHY NODES ====
ID                Hostname  Address         Tags  Zone  Capacity          DataAvail  Version
c40fbe8147de68dd  vm        127.0.0.1:3901              NO ROLE ASSIGNED             v2.4.1
";
    const ASSIGNED: &str = "\
Role changes are staged but not yet committed.
Use `garage layout show` to view staged role changes,
and `garage layout apply` to enact staged changes.
";
    const SHOW_STAGED: &str = "\
==== CURRENT CLUSTER LAYOUT ====
No nodes currently have a role in the cluster.
See `garage status` to view available nodes.

Current cluster layout version: 0

==== STAGED ROLE CHANGES ====
ID                Tags  Zone  Capacity
c40fbe8147de68dd  []    dc1   953.7 MiB


To enact the staged role changes, type:

    garage layout apply --version 1

You can also revert all proposed changes with: garage layout revert
";
    const SHOW_APPLIED: &str = "\
==== CURRENT CLUSTER LAYOUT ====
ID                Tags  Zone  Capacity   Usable capacity
c40fbe8147de68dd  []    dc1   953.7 MiB  953.7 MiB (100.0%)

Zone redundancy: maximum

Current cluster layout version: 1
";
    const VERSION_REFUSED: &str = "Error: ApplyClusterLayout returned InternalError (500): Internal error: Invalid new layout version\n";
    const KEY_EXISTS: &str = "Error: ImportKey returned KeyAlreadyExists (409): Key GK6661646f67656e3067617261 already exists in data store. Even if it is deleted, we can't let you create a new key with the same ID. Sorry.\n";

    /// A node of Garage v2.4.1, fresh or already through the sequence, that
    /// answers as recorded and keeps every call. `layout assign` with the
    /// same zone and capacity says it staged a change on either, and stages
    /// none on the initialized node.
    struct RecordedNode {
        initialized: bool,
        calls: Mutex<Vec<Vec<String>>>,
    }

    impl RecordedNode {
        fn new(initialized: bool) -> Self {
            Self {
                initialized,
                calls: Mutex::default(),
            }
        }

        fn applied(&self) -> Vec<Vec<String>> {
            self.calls
                .lock()
                .unwrap()
                .iter()
                .filter(|call| call.starts_with(&["layout".into(), "apply".into()]))
                .cloned()
                .collect()
        }

        fn called(&self, words: &[&str]) -> bool {
            self.calls
                .lock()
                .unwrap()
                .iter()
                .any(|call| call.iter().take(words.len()).eq(words.iter()))
        }
    }

    impl GarageCli for RecordedNode {
        async fn run(&self, args: &[&str]) -> Result<CliOutput> {
            self.calls
                .lock()
                .unwrap()
                .push(args.iter().map(|a| a.to_string()).collect());
            let answer = |success: bool, stdout: &str, stderr: &str| CliOutput {
                success,
                stdout: stdout.into(),
                stderr: stderr.into(),
            };
            Ok(match args {
                ["status"] => answer(true, STATUS, ""),
                ["layout", "assign", ..] => answer(true, ASSIGNED, ""),
                ["layout", "show"] if self.initialized => answer(true, SHOW_APPLIED, ""),
                ["layout", "show"] => answer(true, SHOW_STAGED, ""),
                ["layout", "apply", "--version", "1"] if !self.initialized => answer(
                    true,
                    "New cluster layout with updated role assignment has been applied in cluster.\n",
                    "",
                ),
                ["layout", "apply", ..] => answer(false, "", VERSION_REFUSED),
                ["key", "import", ..] if self.initialized => answer(false, "", KEY_EXISTS),
                ["key", "import", ..] | ["key", "allow", ..] => answer(true, "", ""),
                other => panic!("no recorded answer for garage {other:?}"),
            })
        }
    }

    /// A node whose `layout show` prints the given text.
    struct ShowOnly(&'static str);

    impl GarageCli for ShowOnly {
        async fn run(&self, args: &[&str]) -> Result<CliOutput> {
            assert_eq!(args, ["layout", "show"]);
            Ok(CliOutput {
                success: true,
                stdout: self.0.into(),
                stderr: String::new(),
            })
        }
    }

    #[tokio::test]
    async fn the_staged_version_is_the_one_layout_show_asks_for() {
        assert_eq!(
            staged_layout_version(&ShowOnly(SHOW_STAGED)).await.unwrap(),
            Some(1)
        );
        assert_eq!(
            staged_layout_version(&ShowOnly(SHOW_APPLIED))
                .await
                .unwrap(),
            None
        );
    }

    #[tokio::test]
    async fn an_apply_line_without_a_version_is_an_error() {
        for show in [
            "To enact the staged role changes, type:\n\n    garage layout apply --version\n",
            "To enact the staged role changes, type:\n\n    garage layout apply --version <n>\n",
        ] {
            let error = staged_layout_version(&ShowOnly(show))
                .await
                .expect_err("an unreadable version");
            assert!(
                matches!(&error, ServiceError::InitFailed(detail) if detail.contains("apply --version")),
                "{error:?}"
            );
        }
    }

    #[tokio::test]
    async fn a_fresh_node_applies_the_layout_it_stages() {
        let node = RecordedNode::new(false);

        initialize_cluster_with(&node).await.expect("initialized");

        assert_eq!(
            node.applied(),
            vec![vec!["layout", "apply", "--version", "1"]]
        );
        assert!(node.called(&[
            "layout",
            "assign",
            "-z",
            "dc1",
            "-c",
            "1G",
            "c40fbe8147de68dd"
        ]));
        assert!(node.called(&["key", "allow", "--create-bucket", GARAGE_KEY_NAME]));
    }

    #[tokio::test]
    async fn an_initialized_node_goes_through_the_sequence_again() {
        // What every gesture and every launch does to a pod's Garage member
        // after its first initialization, issue #494: nothing is staged, so
        // nothing is applied, and the key steps still run.
        let node = RecordedNode::new(true);

        initialize_cluster_with(&node)
            .await
            .expect("initialized again");

        assert!(node.applied().is_empty(), "{:?}", node.applied());
        assert!(node.called(&["key", "import"]));
        assert!(node.called(&["key", "allow", "--create-bucket", GARAGE_KEY_NAME]));
    }
}
