//! Garage cluster initialization.
//!
//! After first start, Garage needs to be initialized:
//! 1. Get node ID from `garage status`
//! 2. Assign layout with `garage layout assign`
//! 3. Apply layout with `garage layout apply`
//! 4. Import the API key with `garage key import`
//! 5. Allow bucket creation with `garage key allow`

use super::model::{GARAGE_ACCESS_KEY_ID, GARAGE_KEY_NAME, GARAGE_SECRET_ACCESS_KEY};
use crate::domain::services::error::{Result, ServiceError};
use crate::infra::error::InfraError;
use crate::infra::{command::silent_async_cmd, paths};
use log::{debug, error, info};
use std::path::Path;
use std::process::Output;
use std::time::Duration;
use tokio::time::sleep;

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
    wait_for_ready(binary_path, config_path).await?;

    info!("[Garage] Service is ready, initializing cluster...");

    let node_id = get_node_id(binary_path, config_path).await?;
    info!("[Garage] Node ID: {}", node_id);

    assign_layout(binary_path, config_path, &node_id).await?;
    apply_layout(binary_path, config_path).await?;
    import_api_key(binary_path, config_path).await?;
    allow_bucket_creation(binary_path, config_path).await?;

    info!("[Garage] Cluster initialization complete");
    Ok(())
}

/// Executes a Garage CLI command and returns the output.
///
/// Async so the (potentially slow) subprocess never blocks a tokio worker.
pub(super) async fn run_garage_command(
    binary_path: &Path,
    config_path: &Path,
    args: &[&str],
) -> Result<Output> {
    let config_str = config_path
        .to_str()
        .ok_or_else(|| InfraError::Path("Non-UTF8 Garage config path".into()))?;
    let mut full_args = vec!["-c", config_str];
    full_args.extend(args);

    silent_async_cmd(binary_path)
        .args(&full_args)
        .output()
        .await
        .map_err(|e| ServiceError::InitFailed(format!("Failed to run garage {}: {}", args[0], e)))
}

/// Waits for Garage to be ready (up to 10 seconds).
async fn wait_for_ready(binary_path: &Path, config_path: &Path) -> Result<()> {
    for i in 0..20 {
        debug!("[Garage] Waiting for startup ({}/20)...", i + 1);
        sleep(Duration::from_millis(500)).await;

        if let Ok(output) = run_garage_command(binary_path, config_path, &["status"]).await
            && output.status.success()
        {
            return Ok(());
        }
    }

    Err(ServiceError::InitFailed(
        "Garage did not become ready within 10 seconds".to_string(),
    ))
}

/// Assigns the node to a layout zone.
async fn assign_layout(binary_path: &Path, config_path: &Path, node_id: &str) -> Result<()> {
    let output = run_garage_command(
        binary_path,
        config_path,
        &["layout", "assign", "-z", "dc1", "-c", "1G", node_id],
    )
    .await?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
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

/// Applies the layout configuration.
async fn apply_layout(binary_path: &Path, config_path: &Path) -> Result<()> {
    let version = get_layout_version(binary_path, config_path).await?;
    info!("[Garage] Applying layout version {}", version);

    let version_str = version.to_string();
    let output = run_garage_command(
        binary_path,
        config_path,
        &["layout", "apply", "--version", &version_str],
    )
    .await?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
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
async fn import_api_key(binary_path: &Path, config_path: &Path) -> Result<()> {
    info!("[Garage] Importing API key...");

    let output = run_garage_command(
        binary_path,
        config_path,
        &[
            "key",
            "import",
            "--yes",
            "-n",
            GARAGE_KEY_NAME,
            GARAGE_ACCESS_KEY_ID,
            GARAGE_SECRET_ACCESS_KEY,
        ],
    )
    .await?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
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
async fn allow_bucket_creation(binary_path: &Path, config_path: &Path) -> Result<()> {
    info!("[Garage] Allowing bucket creation...");

    let output = run_garage_command(
        binary_path,
        config_path,
        &["key", "allow", "--create-bucket", GARAGE_KEY_NAME],
    )
    .await?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        error!("[Garage] Key allow failed: {}", stderr);
        return Err(ServiceError::InitFailed(format!(
            "Key allow failed: {}",
            stderr
        )));
    }
    Ok(())
}

/// Gets the node ID from `garage status`.
async fn get_node_id(binary_path: &Path, config_path: &Path) -> Result<String> {
    let output = run_garage_command(binary_path, config_path, &["status"]).await?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(ServiceError::InitFailed(format!(
            "garage status failed: {}",
            stderr
        )));
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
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

/// Gets the next layout version to apply from `garage layout show`.
async fn get_layout_version(binary_path: &Path, config_path: &Path) -> Result<u32> {
    let output = run_garage_command(binary_path, config_path, &["layout", "show"]).await?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(ServiceError::InitFailed(format!(
            "layout show failed: {}",
            stderr
        )));
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    debug!("[Garage] Layout show output:\n{}", stdout);

    for line in stdout.lines() {
        if !line.contains("apply --version") {
            continue;
        }
        let parts: Vec<&str> = line.split_whitespace().collect();
        if let Some(idx) = parts.iter().position(|&p| p == "--version")
            && let Some(version) = parts.get(idx + 1).and_then(|v| v.parse::<u32>().ok())
        {
            return Ok(version);
        }
    }

    Ok(1)
}
