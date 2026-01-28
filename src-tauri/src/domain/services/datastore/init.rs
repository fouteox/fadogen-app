//! Data directory initialization for datastore services.

use super::model::ServiceType;
use crate::error::{AppError, Result};
use crate::infrastructure::paths;
use log::{debug, info};
use std::path::Path;
use std::process::Command;

/// Initializes the data directory for a service.
/// - Databases: runs init script (initdb, mariadb-install-db, mysqld --initialize-insecure)
/// - Caches: no-op (just creates directories)
pub async fn initialize_data_directory(service_type: ServiceType, major: &str) -> Result<()> {
    let type_str = service_type.as_str();
    let binary_dir = paths::service_binary_dir(type_str, major)?;
    let data_dir = paths::service_data_dir(type_str, major)?;
    let log_dir = paths::service_log_dir(type_str, major)?;

    // Create directories
    tokio::fs::create_dir_all(&data_dir).await?;
    tokio::fs::create_dir_all(&log_dir).await?;

    info!(
        "[{} {}] Data directory: {}",
        service_type.display_name(),
        major,
        data_dir.display()
    );

    match service_type {
        ServiceType::MariaDB => init_mariadb(&binary_dir, &data_dir).await,
        ServiceType::MySQL => init_mysql(&binary_dir, &data_dir).await,
        ServiceType::PostgreSQL => init_postgresql(&binary_dir, &data_dir).await,
        ServiceType::Redis | ServiceType::Valkey => {
            debug!(
                "[{} {}] No initialization needed for cache services",
                service_type.display_name(),
                major
            );
            Ok(())
        }
    }
}

/// Initializes MariaDB data directory.
async fn init_mariadb(binary_dir: &Path, data_dir: &Path) -> Result<()> {
    // Skip if already initialized
    if data_dir.join("mysql").exists() {
        debug!("[MariaDB] Data directory already initialized");
        return Ok(());
    }

    info!("[MariaDB] Initializing data directory...");

    let script = binary_dir.join("scripts").join("mariadb-install-db");
    if !script.exists() {
        return Err(AppError::ServiceInitFailed(format!(
            "MariaDB install script not found at {}",
            script.display()
        )));
    }

    let binary_dir = binary_dir.to_path_buf();
    let data_dir = data_dir.to_path_buf();

    tokio::task::spawn_blocking(move || {
        let output = Command::new(&script)
            .args([
                &format!("--basedir={}", binary_dir.display()),
                &format!("--datadir={}", data_dir.display()),
                "--auth-root-authentication-method=normal",
            ])
            .output()?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(AppError::ServiceInitFailed(format!(
                "MariaDB initialization failed: {}",
                stderr
            )));
        }

        info!("[MariaDB] Data directory initialized successfully");
        Ok(())
    })
    .await
    .map_err(|e| AppError::ServiceInitFailed(format!("Task join error: {}", e)))?
}

/// Initializes MySQL data directory.
async fn init_mysql(binary_dir: &Path, data_dir: &Path) -> Result<()> {
    // Skip if already initialized
    if data_dir.join("mysql").exists() {
        debug!("[MySQL] Data directory already initialized");
        return Ok(());
    }

    info!("[MySQL] Initializing data directory...");

    #[cfg(windows)]
    let mysqld = binary_dir.join("bin").join("mysqld.exe");
    #[cfg(not(windows))]
    let mysqld = binary_dir.join("bin").join("mysqld");

    if !mysqld.exists() {
        return Err(AppError::ServiceInitFailed(format!(
            "MySQL binary not found at {}",
            mysqld.display()
        )));
    }

    let data_dir = data_dir.to_path_buf();

    tokio::task::spawn_blocking(move || {
        let output = Command::new(&mysqld)
            .args([
                "--initialize-insecure",
                &format!("--datadir={}", data_dir.display()),
            ])
            .output()?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(AppError::ServiceInitFailed(format!(
                "MySQL initialization failed: {}",
                stderr
            )));
        }

        info!("[MySQL] Data directory initialized successfully");
        Ok(())
    })
    .await
    .map_err(|e| AppError::ServiceInitFailed(format!("Task join error: {}", e)))?
}

/// Initializes PostgreSQL data directory.
async fn init_postgresql(binary_dir: &Path, data_dir: &Path) -> Result<()> {
    // Skip if already initialized
    if data_dir.join("PG_VERSION").exists() {
        debug!("[PostgreSQL] Data directory already initialized");
        return Ok(());
    }

    info!("[PostgreSQL] Initializing data directory...");

    #[cfg(windows)]
    let initdb = binary_dir.join("bin").join("initdb.exe");
    #[cfg(not(windows))]
    let initdb = binary_dir.join("bin").join("initdb");

    if !initdb.exists() {
        return Err(AppError::ServiceInitFailed(format!(
            "PostgreSQL initdb not found at {}",
            initdb.display()
        )));
    }

    let share_dir = binary_dir.join("share").join("postgresql");
    let data_dir = data_dir.to_path_buf();

    tokio::task::spawn_blocking(move || {
        let mut cmd = Command::new(&initdb);
        cmd.args([
            "-D",
            &data_dir.to_string_lossy(),
            "-U",
            "root",
            "--locale=C",
            "--encoding=UTF8",
            "--auth-local=trust",
            "--auth-host=trust",
        ]);

        // Add share directory if it exists
        if share_dir.exists() {
            cmd.args(["-L", &share_dir.to_string_lossy()]);
        }

        let output = cmd.output()?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(AppError::ServiceInitFailed(format!(
                "PostgreSQL initialization failed: {}",
                stderr
            )));
        }

        info!("[PostgreSQL] Data directory initialized successfully");
        Ok(())
    })
    .await
    .map_err(|e| AppError::ServiceInitFailed(format!("Task join error: {}", e)))?
}
