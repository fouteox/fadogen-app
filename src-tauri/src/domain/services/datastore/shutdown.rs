//! How a datastore is told to stop.
//!
//! On Unix every engine takes SIGTERM as a request: it writes what it holds
//! and exits. Windows has no such signal, and a server ended there by its
//! process loses what it kept in memory, every write since the last snapshot
//! for Redis and Valkey, and opens on a crash recovery next time for the
//! others. Each engine is therefore asked through its own protocol, and only
//! one that does not answer in time is ended.

use super::model::RunningService;
use crate::domain::services::core::process::graceful_stop;

/// Stops a running service, blocking until its process is gone.
pub(super) fn stop(service: &mut RunningService) {
    #[cfg(windows)]
    if let Err(reason) = ask(service) {
        log::warn!(
            "[{} {}] Not stopped by its own request, ending its process: {reason}",
            service.service_type.display_name(),
            service.major
        );
    } else {
        return;
    }
    graceful_stop(&mut service.child, service.pid);
}

/// Has the engine stop by itself, an error saying why it did not.
#[cfg(windows)]
fn ask(service: &mut RunningService) -> crate::domain::services::error::Result<()> {
    use crate::domain::services::error::ServiceError;
    use crate::infra::paths;

    let type_str = service.service_type.as_str();
    request::stop_request(
        service.service_type,
        &paths::service_binary_dir(type_str, &service.major)?,
        &paths::service_data_dir(type_str, &service.major)?,
        service.port,
    )
    .send()?;
    if request::exits_within(&mut service.child, request::ANSWER_TIMEOUT) {
        Ok(())
    } else {
        Err(ServiceError::InitFailed("still running".into()))
    }
}

#[cfg(any(windows, test))]
pub(super) mod request {
    use std::io::Write;
    use std::net::{Ipv4Addr, TcpStream};
    use std::path::{Path, PathBuf};
    #[cfg(windows)]
    use std::process::Child;
    use std::process::Stdio;
    use std::time::Duration;

    use crate::domain::services::datastore::model::ServiceType;
    use crate::infra::command::silent_cmd;

    /// How long an engine may take to write what it holds and exit, the
    /// time SIGTERM leaves it on the other platforms.
    #[cfg(windows)]
    pub const ANSWER_TIMEOUT: Duration = Duration::from_secs(5);

    /// The request each engine reads as its own clean stop.
    #[derive(Debug, PartialEq, Eq)]
    pub enum StopRequest {
        /// Redis and Valkey save their data set, then exit.
        Resp { port: u16 },
        /// A program of the engine's own bundle.
        Program { path: PathBuf, args: Vec<String> },
    }

    pub fn stop_request(
        service_type: ServiceType,
        binary_dir: &Path,
        data_dir: &Path,
        port: u16,
    ) -> StopRequest {
        // The passwordless root the initialization leaves. One the developer
        // gave a password refuses, and the caller ends the process.
        let sql = |client: &str| StopRequest::Program {
            path: binary_dir.join("bin").join(client),
            args: [
                "--no-defaults",
                "--protocol=tcp",
                "-h127.0.0.1",
                &format!("-P{port}"),
                "-uroot",
                "-e",
                "SHUTDOWN",
            ]
            .map(str::to_string)
            .into(),
        };
        match service_type {
            ServiceType::Redis | ServiceType::Valkey => StopRequest::Resp { port },
            ServiceType::MariaDB => sql("mariadb.exe"),
            ServiceType::MySQL => sql("mysql.exe"),
            ServiceType::PostgreSQL => StopRequest::Program {
                path: binary_dir.join("bin").join("pg_ctl.exe"),
                args: vec![
                    "stop".into(),
                    "-D".into(),
                    data_dir.to_string_lossy().into_owned(),
                    // Open sessions are ended, not waited for.
                    "-m".into(),
                    "fast".into(),
                    "-W".into(),
                ],
            },
        }
    }

    impl StopRequest {
        /// Sends the request without waiting for the engine to act on it.
        pub fn send(&self) -> std::io::Result<()> {
            match self {
                Self::Resp { port } => {
                    let timeout = Duration::from_secs(1);
                    let mut stream =
                        TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, *port).into(), timeout)?;
                    stream.set_write_timeout(Some(timeout))?;
                    stream.write_all(b"*1\r\n$8\r\nSHUTDOWN\r\n")
                }
                Self::Program { path, args } => silent_cmd(path)
                    .args(args)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .map(|_| ()),
            }
        }
    }

    /// Whether `child` exits by itself within `timeout`.
    #[cfg(windows)]
    pub fn exits_within(child: &mut Child, timeout: Duration) -> bool {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            if !matches!(child.try_wait(), Ok(None)) {
                return true;
            }
            if std::time::Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::request::{StopRequest, stop_request};
    use crate::domain::services::datastore::model::ServiceType;
    use std::io::Read;
    use std::path::Path;

    #[test]
    fn a_cache_is_asked_to_save_and_exit_over_its_own_protocol() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = server.local_addr().unwrap().port();
        for service_type in [ServiceType::Redis, ServiceType::Valkey] {
            stop_request(service_type, Path::new("bin"), Path::new("data"), port)
                .send()
                .unwrap();
            let mut received = String::new();
            server
                .accept()
                .unwrap()
                .0
                .read_to_string(&mut received)
                .unwrap();
            assert_eq!(received, "*1\r\n$8\r\nSHUTDOWN\r\n");
        }
    }

    #[test]
    fn a_cache_that_does_not_listen_cannot_be_asked() {
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        assert!(StopRequest::Resp { port }.send().is_err());
    }

    #[test]
    fn a_database_is_asked_through_a_program_of_its_own_bundle() {
        let request = |service_type| {
            let StopRequest::Program { path, args } = stop_request(
                service_type,
                Path::new("bundle"),
                Path::new("the data"),
                3307,
            ) else {
                panic!("{service_type:?} is asked by a program");
            };
            (path, args.join(" "))
        };
        let bin = Path::new("bundle").join("bin");
        let sql = "--no-defaults --protocol=tcp -h127.0.0.1 -P3307 -uroot -e SHUTDOWN";
        assert_eq!(
            request(ServiceType::MariaDB),
            (bin.join("mariadb.exe"), sql.to_string())
        );
        assert_eq!(
            request(ServiceType::MySQL),
            (bin.join("mysql.exe"), sql.to_string())
        );
        assert_eq!(
            request(ServiceType::PostgreSQL),
            (
                bin.join("pg_ctl.exe"),
                "stop -D the data -m fast -W".to_string()
            )
        );
    }
}
