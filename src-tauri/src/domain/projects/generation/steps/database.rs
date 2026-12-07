//! Creates the project's database on a running native database service.
//!
//! Container mode never reaches this step's action: the pod bootstraps its
//! database from the project's `.env` (ADR 0016), so the pipeline receives no
//! [`NativeDatabase`] target there. Creation is idempotent and never drops
//! anything: `CREATE DATABASE IF NOT EXISTS` on MariaDB/MySQL, an existence
//! check before `CREATE DATABASE` on PostgreSQL.

use crate::domain::projects::error::ProjectError;
use crate::domain::projects::generation::process::CommandRunner;
use crate::domain::services::datastore::model::ServiceType;
use crate::infra::command::silent_cmd;
use crate::shared::event_emitter::EventEmitter;
use std::path::{Path, PathBuf};

type Result<T> = crate::domain::projects::error::Result<T>;

const STEP_NAME: &str = "creatingDatabase";

/// A native database service observed running before the pipeline started,
/// resolved to the managed binary directory its client lives in. Absence
/// means the step must not act: container mode, SQLite, or a service not
/// observed running at the port the `.env` points at.
#[derive(Debug, Clone)]
pub struct NativeDatabase {
    pub service_type: ServiceType,
    pub binary_dir: PathBuf,
    pub port: u16,
}

/// Selects the running datastore the project's `.env` will point at: same
/// engine, same port. Any mismatch (SQLite, service not running, port drift)
/// yields `None` so the step stays inactive rather than acting on a state it
/// has not observed.
pub fn matching_running_database(
    requested: Option<ServiceType>,
    running: &[(ServiceType, String, u16)],
    env_db_port: Option<u16>,
) -> Option<(ServiceType, String, u16)> {
    let wanted = requested?;
    // `build_env_values` falls back to the engine's default port when no
    // installed service resolved; the match must target that same effective
    // port, or a service running on it would never receive its database.
    let port = env_db_port.unwrap_or(wanted.default_port());
    running
        .iter()
        .find(|(service_type, _, p)| *service_type == wanted && *p == port)
        .cloned()
}

/// Creates the database on the target service if it does not exist yet.
pub async fn create_database(
    runner: &impl CommandRunner,
    target: &NativeDatabase,
    database: &str,
    emitter: &EventEmitter,
) -> Result<()> {
    ensure_bare_identifier(database)?;

    match target.service_type {
        ServiceType::MariaDB => {
            let (executable, args) =
                mysql_family_create_command("mariadb", &target.binary_dir, target.port, database);
            run(runner, executable, args, Some(emitter)).await?;
        }
        ServiceType::MySQL => {
            let (executable, args) =
                mysql_family_create_command("mysql", &target.binary_dir, target.port, database);
            run(runner, executable, args, Some(emitter)).await?;
        }
        ServiceType::PostgreSQL => {
            let (executable, args) =
                postgres_exists_command(&target.binary_dir, target.port, database);
            let stdout = run(runner, executable, args, None).await?;
            if postgres_database_exists(&stdout) {
                log::info!("[Generation] Database '{database}' already exists, nothing to create");
                return Ok(());
            }
            let (executable, args) =
                postgres_create_command(&target.binary_dir, target.port, database);
            run(runner, executable, args, Some(emitter)).await?;
        }
        ServiceType::Redis | ServiceType::Valkey => {
            return Err(ProjectError::GenerationFailed {
                step: STEP_NAME.into(),
                detail: format!(
                    "{} is not a database service",
                    target.service_type.display_name()
                ),
            });
        }
    }

    Ok(())
}

async fn run(
    runner: &impl CommandRunner,
    executable: PathBuf,
    args: Vec<String>,
    emitter: Option<&EventEmitter>,
) -> Result<String> {
    let mut cmd = silent_cmd(&executable);
    cmd.args(&args);
    runner.run(cmd, STEP_NAME, emitter).await
}

/// The database name is interpolated into SQL below, so it must be a bare
/// identifier ([a-z0-9_], non-empty), the charset `database_name` guarantees.
/// A violation is a programming error, refused before any gesture runs.
fn ensure_bare_identifier(name: &str) -> Result<()> {
    let valid = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    if valid {
        Ok(())
    } else {
        Err(ProjectError::GenerationFailed {
            step: STEP_NAME.into(),
            detail: format!("invalid database identifier: {name:?}"),
        })
    }
}

/// Returns the platform-specific client executable path under `bin/`.
fn client_path(binary_dir: &Path, name: &str) -> PathBuf {
    #[cfg(windows)]
    let exe_name = format!("{name}.exe");
    #[cfg(not(windows))]
    let exe_name = name.to_string();

    binary_dir.join("bin").join(exe_name)
}

/// Builds the idempotent creation command for MariaDB/MySQL. Both clients
/// share the same flags; `--protocol=tcp` pins the connection to
/// `127.0.0.1:<port>` even if a socket is available.
fn mysql_family_create_command(
    client: &str,
    binary_dir: &Path,
    port: u16,
    database: &str,
) -> (PathBuf, Vec<String>) {
    (
        client_path(binary_dir, client),
        vec![
            "--host=127.0.0.1".to_string(),
            format!("--port={port}"),
            "--protocol=tcp".to_string(),
            "--user=root".to_string(),
            format!("--execute=CREATE DATABASE IF NOT EXISTS `{database}`"),
        ],
    )
}

/// Builds the existence check for PostgreSQL, which lacks `IF NOT EXISTS`.
/// `--no-password` fails instead of prompting if trust auth were ever lost.
fn postgres_exists_command(binary_dir: &Path, port: u16, database: &str) -> (PathBuf, Vec<String>) {
    (
        client_path(binary_dir, "psql"),
        vec![
            "--host=127.0.0.1".to_string(),
            format!("--port={port}"),
            "--username=root".to_string(),
            "--dbname=postgres".to_string(),
            "--no-password".to_string(),
            "--tuples-only".to_string(),
            "--no-align".to_string(),
            format!("--command=SELECT 1 FROM pg_database WHERE datname = '{database}'"),
        ],
    )
}

/// Builds the PostgreSQL creation command, run only after the existence check
/// came back empty.
fn postgres_create_command(binary_dir: &Path, port: u16, database: &str) -> (PathBuf, Vec<String>) {
    (
        client_path(binary_dir, "psql"),
        vec![
            "--host=127.0.0.1".to_string(),
            format!("--port={port}"),
            "--username=root".to_string(),
            "--dbname=postgres".to_string(),
            "--no-password".to_string(),
            format!("--command=CREATE DATABASE \"{database}\""),
        ],
    )
}

/// Parses the `--tuples-only --no-align` output of the existence check.
fn postgres_database_exists(stdout: &str) -> bool {
    stdout.trim() == "1"
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bin_dir() -> PathBuf {
        PathBuf::from("/managed/mariadb/11")
    }

    #[test]
    fn test_matching_running_database_none_for_sqlite() {
        let running = vec![(ServiceType::MariaDB, "11".to_string(), 3306)];
        assert_eq!(matching_running_database(None, &running, Some(3306)), None);
    }

    #[test]
    fn test_matching_running_database_none_when_not_running() {
        let running = vec![(ServiceType::Redis, "7".to_string(), 6379)];
        assert_eq!(
            matching_running_database(Some(ServiceType::MariaDB), &running, Some(3306)),
            None
        );
    }

    #[test]
    fn test_matching_running_database_none_on_port_mismatch() {
        // The .env points at the installed service's port; a running instance
        // on another port is not the one the project will connect to.
        let running = vec![(ServiceType::MariaDB, "11".to_string(), 3307)];
        assert_eq!(
            matching_running_database(Some(ServiceType::MariaDB), &running, Some(3306)),
            None
        );
    }

    #[test]
    fn test_matching_running_database_falls_back_to_default_port() {
        // Without a resolved port the .env targets the engine's default port;
        // a service running there is the one the project will connect to.
        let running = vec![(ServiceType::MariaDB, "11".to_string(), 3306)];
        assert_eq!(
            matching_running_database(Some(ServiceType::MariaDB), &running, None),
            Some((ServiceType::MariaDB, "11".to_string(), 3306))
        );
        let elsewhere = vec![(ServiceType::MariaDB, "11".to_string(), 3307)];
        assert_eq!(
            matching_running_database(Some(ServiceType::MariaDB), &elsewhere, None),
            None
        );
    }

    #[test]
    fn test_matching_running_database_match() {
        let running = vec![
            (ServiceType::Redis, "7".to_string(), 6379),
            (ServiceType::MariaDB, "11".to_string(), 3306),
        ];
        assert_eq!(
            matching_running_database(Some(ServiceType::MariaDB), &running, Some(3306)),
            Some((ServiceType::MariaDB, "11".to_string(), 3306))
        );
    }

    /// The client `name` as installed on this platform, its executable
    /// suffix included.
    fn client(name: &str) -> PathBuf {
        bin_dir()
            .join("bin")
            .join(format!("{name}{}", std::env::consts::EXE_SUFFIX))
    }

    #[test]
    fn test_mariadb_create_command() {
        let (exe, args) = mysql_family_create_command("mariadb", &bin_dir(), 3307, "my_app_2");
        assert_eq!(exe, client("mariadb"));
        assert_eq!(
            args,
            vec![
                "--host=127.0.0.1",
                "--port=3307",
                "--protocol=tcp",
                "--user=root",
                "--execute=CREATE DATABASE IF NOT EXISTS `my_app_2`",
            ]
        );
    }

    #[test]
    fn test_mysql_create_command_uses_mysql_client() {
        let (exe, args) = mysql_family_create_command("mysql", &bin_dir(), 3306, "myapp");
        assert_eq!(exe, client("mysql"));
        assert!(
            args.contains(&"--execute=CREATE DATABASE IF NOT EXISTS `myapp`".to_string()),
            "creation must be idempotent, got {args:?}"
        );
    }

    #[test]
    fn test_postgres_exists_command() {
        let (exe, args) = postgres_exists_command(&bin_dir(), 5433, "my_app");
        assert_eq!(exe, client("psql"));
        assert_eq!(
            args,
            vec![
                "--host=127.0.0.1",
                "--port=5433",
                "--username=root",
                "--dbname=postgres",
                "--no-password",
                "--tuples-only",
                "--no-align",
                "--command=SELECT 1 FROM pg_database WHERE datname = 'my_app'",
            ]
        );
    }

    #[test]
    fn test_postgres_create_command() {
        let (exe, args) = postgres_create_command(&bin_dir(), 5432, "my_app");
        assert_eq!(exe, client("psql"));
        assert_eq!(
            args,
            vec![
                "--host=127.0.0.1",
                "--port=5432",
                "--username=root",
                "--dbname=postgres",
                "--no-password",
                "--command=CREATE DATABASE \"my_app\"",
            ]
        );
    }

    #[test]
    fn test_no_command_ever_drops() {
        for (_, args) in [
            mysql_family_create_command("mariadb", &bin_dir(), 3306, "myapp"),
            mysql_family_create_command("mysql", &bin_dir(), 3306, "myapp"),
            postgres_exists_command(&bin_dir(), 5432, "myapp"),
            postgres_create_command(&bin_dir(), 5432, "myapp"),
        ] {
            assert!(
                !args.iter().any(|a| a.to_uppercase().contains("DROP")),
                "no command may ever drop anything: {args:?}"
            );
        }
    }

    #[test]
    fn test_postgres_database_exists_parsing() {
        assert!(postgres_database_exists("1\n"));
        assert!(!postgres_database_exists(""));
        assert!(!postgres_database_exists("\n"));
    }

    #[test]
    fn test_ensure_bare_identifier_accepts_sanitized_names() {
        for name in ["myapp", "my_app_2", "a1", "123"] {
            assert!(ensure_bare_identifier(name).is_ok(), "{name} refused");
        }
    }

    #[test]
    fn test_ensure_bare_identifier_refuses_unsanitized_names() {
        for name in ["", "My App", "app-name", "app`; DROP DATABASE x", "café"] {
            assert!(ensure_bare_identifier(name).is_err(), "{name:?} accepted");
        }
    }
}
