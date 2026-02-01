//! Garage cluster initialization.
//!
//! After first start, Garage needs to be initialized:
//! 1. Get node ID from `garage status`
//! 2. Assign layout with `garage layout assign`
//! 3. Apply layout with `garage layout apply`
//! 4. Import the API key with `garage key import`
//! 5. Allow bucket creation with `garage key allow`

use super::model::{GARAGE_ACCESS_KEY_ID, GARAGE_SECRET_ACCESS_KEY};
use crate::error::{AppError, Result};
use crate::infrastructure::paths;
use log::{debug, error, info};
use std::path::Path;
use std::process::{Command, Output};
use std::time::Duration;
use tokio::time::sleep;

/// Initializes the Garage cluster after first start.
///
/// This function:
/// 1. Waits for Garage to be ready
/// 2. Gets the node ID
/// 3. Assigns the node to a zone with 1G capacity
/// 4. Applies the layout
/// 5. Imports the fixed API key
/// 6. Allows bucket creation for the key
pub async fn initialize_cluster() -> Result<()> {
    let config_path = paths::garage_config_path()?;
    let binary_path = paths::garage_binary_path()?;

    wait_for_ready(&binary_path, &config_path).await?;

    info!("[Garage] Service is ready, initializing cluster...");

    let node_id = get_node_id(&binary_path, &config_path)?;
    info!("[Garage] Node ID: {}", node_id);

    assign_layout(&binary_path, &config_path, &node_id)?;
    apply_layout(&binary_path, &config_path)?;
    import_api_key(&binary_path, &config_path)?;
    allow_bucket_creation(&binary_path, &config_path)?;

    info!("[Garage] Cluster initialization complete");
    Ok(())
}

/// Executes a Garage CLI command and returns the output.
fn run_garage_command(binary_path: &Path, config_path: &Path, args: &[&str]) -> Result<Output> {
    let config_str = config_path.to_str().unwrap();
    let mut full_args = vec!["-c", config_str];
    full_args.extend(args);

    Command::new(binary_path)
        .args(&full_args)
        .output()
        .map_err(|e| AppError::ServiceInitFailed(format!("Failed to run garage {}: {}", args[0], e)))
}

/// Waits for Garage to be ready (up to 10 seconds).
async fn wait_for_ready(binary_path: &Path, config_path: &Path) -> Result<()> {
    for i in 0..20 {
        debug!("[Garage] Waiting for startup ({}/20)...", i + 1);
        sleep(Duration::from_millis(500)).await;

        if let Ok(output) = run_garage_command(binary_path, config_path, &["status"]) {
            if output.status.success() {
                return Ok(());
            }
        }
    }

    Err(AppError::ServiceInitFailed(
        "Garage did not become ready within 10 seconds".to_string(),
    ))
}

/// Assigns the node to a layout zone.
fn assign_layout(binary_path: &Path, config_path: &Path, node_id: &str) -> Result<()> {
    let output = run_garage_command(
        binary_path,
        config_path,
        &["layout", "assign", "-z", "dc1", "-c", "1G", node_id],
    )?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        if !stderr.contains("already has a role") {
            error!("[Garage] Layout assign failed: {}", stderr);
            return Err(AppError::ServiceInitFailed(format!(
                "Layout assign failed: {}",
                stderr
            )));
        }
        debug!("[Garage] Node already assigned, continuing...");
    }
    Ok(())
}

/// Applies the layout configuration.
fn apply_layout(binary_path: &Path, config_path: &Path) -> Result<()> {
    let version = get_layout_version(binary_path, config_path)?;
    info!("[Garage] Applying layout version {}", version);

    let version_str = version.to_string();
    let output = run_garage_command(
        binary_path,
        config_path,
        &["layout", "apply", "--version", &version_str],
    )?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        if !stderr.contains("this layout is already applied") && !stderr.contains("nothing to apply") {
            error!("[Garage] Layout apply failed: {}", stderr);
            return Err(AppError::ServiceInitFailed(format!(
                "Layout apply failed: {}",
                stderr
            )));
        }
    }
    Ok(())
}

/// Imports the fixed API key.
fn import_api_key(binary_path: &Path, config_path: &Path) -> Result<()> {
    info!("[Garage] Importing API key...");

    let output = run_garage_command(
        binary_path,
        config_path,
        &[
            "key", "import", "--yes", "-n", "spin-garage-key",
            GARAGE_ACCESS_KEY_ID, GARAGE_SECRET_ACCESS_KEY,
        ],
    )?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        if !stderr.contains("already exists") {
            error!("[Garage] Key import failed: {}", stderr);
            return Err(AppError::ServiceInitFailed(format!(
                "Key import failed: {}",
                stderr
            )));
        }
        debug!("[Garage] Key already exists, continuing...");
    }
    Ok(())
}

/// Allows bucket creation for the API key.
fn allow_bucket_creation(binary_path: &Path, config_path: &Path) -> Result<()> {
    info!("[Garage] Allowing bucket creation...");

    let output = run_garage_command(
        binary_path,
        config_path,
        &["key", "allow", "--create-bucket", "spin-garage-key"],
    )?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        error!("[Garage] Key allow failed: {}", stderr);
        return Err(AppError::ServiceInitFailed(format!(
            "Key allow failed: {}",
            stderr
        )));
    }
    Ok(())
}

/// Gets the node ID from `garage status`.
fn get_node_id(binary_path: &Path, config_path: &Path) -> Result<String> {
    let output = run_garage_command(binary_path, config_path, &["status"])?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(AppError::ServiceInitFailed(format!(
            "garage status failed: {}",
            stderr
        )));
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    debug!("[Garage] Status output:\n{}", stdout);

    // Parse output to find the node ID (64-char hex, but status shows truncated version)
    for line in stdout.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if let Some(&potential_id) = parts.first() {
            if potential_id.len() >= 16 && potential_id.chars().all(|c| c.is_ascii_hexdigit()) {
                return Ok(potential_id.to_string());
            }
        }
    }

    Err(AppError::ServiceInitFailed(
        "Could not find node ID in garage status output".to_string(),
    ))
}

/// Gets the next layout version to apply from `garage layout show`.
fn get_layout_version(binary_path: &Path, config_path: &Path) -> Result<u32> {
    let output = run_garage_command(binary_path, config_path, &["layout", "show"])?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(AppError::ServiceInitFailed(format!(
            "layout show failed: {}",
            stderr
        )));
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    debug!("[Garage] Layout show output:\n{}", stdout);

    // Look for "apply --version N" in the output
    for line in stdout.lines() {
        if !line.contains("apply --version") {
            continue;
        }
        let parts: Vec<&str> = line.split_whitespace().collect();
        if let Some(idx) = parts.iter().position(|&p| p == "--version") {
            if let Some(version) = parts.get(idx + 1).and_then(|v| v.parse::<u32>().ok()) {
                return Ok(version);
            }
        }
    }

    // Default to version 1 if not found
    Ok(1)
}
