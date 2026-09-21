//! Buckets of generated projects on the local Garage.

use super::initializer::{CliOutput, GarageCli, NativeCli};
use super::model::GARAGE_KEY_NAME;
use crate::domain::services::error::{Result, ServiceError};
use crate::infra::paths;
use log::{debug, info};

/// Creates the project's bucket unless it already exists, then grants the
/// Fadogen key read, write and owner rights on it, the key imported at
/// cluster initialization, which is the one the project's `.env` carries.
///
/// Garage has no idempotent form of `bucket create`: a name that already
/// exists fails like any other error. Asking for the bucket's info tells the
/// two apart without matching the CLI's error text.
pub async fn ensure_project_bucket(bucket: &str) -> Result<()> {
    ensure_bucket_at(
        &paths::garage_binary_path()?,
        &paths::garage_config_path()?,
        bucket,
    )
    .await
}

/// The same provisioning against the node the given config describes. The
/// installation passes its own paths; a throwaway cluster passes a temporary
/// pair, which is what keeps the qualification off the user's data.
pub async fn ensure_bucket_at(
    binary_path: &std::path::Path,
    config_path: &std::path::Path,
    bucket: &str,
) -> Result<()> {
    ensure_bucket_with(
        &NativeCli {
            binary_path,
            config_path,
        },
        bucket,
    )
    .await
}

/// The provisioning itself, against whatever node `cli` reaches: the native
/// installation, or the Garage member of a project pod.
pub async fn ensure_bucket_with(cli: &impl GarageCli, bucket: &str) -> Result<()> {
    let created = cli.run(&["bucket", "create", bucket]).await?;
    if !created.success {
        let existing = cli.run(&["bucket", "info", bucket]).await?;
        if !existing.success {
            return Err(command_failed("create", &created));
        }
        debug!("[Garage] Bucket '{}' already exists", bucket);
    }

    let allowed = cli
        .run(&[
            "bucket",
            "allow",
            "--read",
            "--write",
            "--owner",
            bucket,
            "--key",
            GARAGE_KEY_NAME,
        ])
        .await?;
    if !allowed.success {
        return Err(command_failed("allow", &allowed));
    }

    info!(
        "[Garage] Bucket '{}' ready for key '{}'",
        bucket, GARAGE_KEY_NAME
    );
    Ok(())
}

/// Wraps a failed `garage bucket` invocation into a service error carrying its stderr.
fn command_failed(subcommand: &str, output: &CliOutput) -> ServiceError {
    ServiceError::InitFailed(format!(
        "garage bucket {} failed: {}",
        subcommand,
        output.stderr.trim()
    ))
}
