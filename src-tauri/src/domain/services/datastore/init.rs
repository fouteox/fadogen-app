//! Data directory initialization for datastore services.

use super::model::ServiceType;
use crate::domain::services::error::{Result, ServiceError};
use crate::infra::{command::silent_cmd, paths};
use log::{debug, info};
use std::path::{Path, PathBuf};

/// Configuration for a datastore service initialization.
struct InitConfig {
    /// File/directory marker that indicates initialization is complete.
    marker: &'static str,
}

const MARIADB_CONFIG: InitConfig = InitConfig { marker: "mysql" };
const MYSQL_CONFIG: InitConfig = InitConfig { marker: "mysql" };
const POSTGRESQL_CONFIG: InitConfig = InitConfig {
    marker: "PG_VERSION",
};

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

    let name = service_type.display_name();
    match service_type {
        ServiceType::MariaDB => init_mariadb(name, &binary_dir, &data_dir).await,
        ServiceType::MySQL => init_mysql(name, &binary_dir, &data_dir).await,
        ServiceType::PostgreSQL => init_postgresql(name, &binary_dir, &data_dir).await,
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

/// Generic initialization runner that handles the common pattern.
async fn run_init<F>(
    name: &str,
    config: &InitConfig,
    data_dir: &Path,
    build_command: F,
) -> Result<()>
where
    F: FnOnce() -> (PathBuf, Vec<String>) + Send + 'static,
{
    if data_dir.join(config.marker).exists() {
        debug!("[{}] Data directory already initialized", name);
        return Ok(());
    }

    info!("[{}] Initializing data directory...", name);

    let (executable, args) = build_command();

    if !executable.exists() {
        return Err(ServiceError::InitFailed(format!(
            "{} executable not found at {}",
            name,
            executable.display()
        )));
    }

    let name = name.to_string();
    tokio::task::spawn_blocking(move || {
        let output = silent_cmd(&executable).args(&args).output()?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(ServiceError::InitFailed(format!(
                "{} initialization failed: {}",
                name, stderr
            )));
        }
        info!("[{}] Data directory initialized successfully", name);
        Ok(())
    })
    .await
    .map_err(|e| ServiceError::InitFailed(format!("Task join error: {}", e)))?
}

/// Returns the platform-specific executable path.
fn executable_path(binary_dir: &Path, subdir: &str, name: &str) -> PathBuf {
    #[cfg(windows)]
    let exe_name = format!("{}.exe", name);
    #[cfg(not(windows))]
    let exe_name = name.to_string();

    binary_dir.join(subdir).join(exe_name)
}

/// Builds the MariaDB initialization command.
fn mariadb_command(binary_dir: &Path, data_dir: &Path) -> (PathBuf, Vec<String>) {
    #[cfg(windows)]
    let script = executable_path(binary_dir, "bin", "mysql_install_db");
    #[cfg(not(windows))]
    let script = binary_dir.join("scripts").join("mariadb-install-db");

    #[cfg(windows)]
    let args = vec![format!("--datadir={}", data_dir.display())];
    #[cfg(not(windows))]
    let args = vec![
        format!("--datadir={}", data_dir.display()),
        format!("--basedir={}", binary_dir.display()),
        "--auth-root-authentication-method=normal".to_string(),
    ];

    (script, args)
}

/// Builds the MySQL initialization command.
fn mysql_command(binary_dir: &Path, data_dir: &Path) -> (PathBuf, Vec<String>) {
    let mysqld = executable_path(binary_dir, "bin", "mysqld");
    let args = vec![
        "--initialize-insecure".to_string(),
        format!("--datadir={}", data_dir.display()),
    ];

    (mysqld, args)
}

/// Builds the PostgreSQL initialization command.
fn postgresql_command(binary_dir: &Path, data_dir: &Path) -> (PathBuf, Vec<String>) {
    let initdb = executable_path(binary_dir, "bin", "initdb");
    let mut args = vec![
        "-D".to_string(),
        data_dir.to_string_lossy().to_string(),
        "-U".to_string(),
        "root".to_string(),
        "--locale=C".to_string(),
        "--encoding=UTF8".to_string(),
        "--auth-local=trust".to_string(),
        "--auth-host=trust".to_string(),
    ];

    let share_dir = binary_dir.join("share").join("postgresql");
    if share_dir.exists() {
        args.extend(["-L".to_string(), share_dir.to_string_lossy().to_string()]);
    }

    (initdb, args)
}

/// Initializes MariaDB data directory.
pub(super) async fn init_mariadb(name: &str, binary_dir: &Path, data_dir: &Path) -> Result<()> {
    let bd = binary_dir.to_path_buf();
    let dd = data_dir.to_path_buf();
    run_init(name, &MARIADB_CONFIG, data_dir, move || {
        mariadb_command(&bd, &dd)
    })
    .await
}

/// Initializes MySQL data directory.
pub(super) async fn init_mysql(name: &str, binary_dir: &Path, data_dir: &Path) -> Result<()> {
    let bd = binary_dir.to_path_buf();
    let dd = data_dir.to_path_buf();
    run_init(name, &MYSQL_CONFIG, data_dir, move || {
        mysql_command(&bd, &dd)
    })
    .await
}

/// Initializes PostgreSQL data directory.
pub(super) async fn init_postgresql(name: &str, binary_dir: &Path, data_dir: &Path) -> Result<()> {
    let bd = binary_dir.to_path_buf();
    let dd = data_dir.to_path_buf();
    run_init(name, &POSTGRESQL_CONFIG, data_dir, move || {
        postgresql_command(&bd, &dd)
    })
    .await
}
