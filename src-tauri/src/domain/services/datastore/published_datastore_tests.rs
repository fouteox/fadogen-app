//! The bench of the datastore builds binaries.fadogen.app publishes for this
//! Windows host: every major of MariaDB, and the highest one of each other
//! engine, is fetched, initialized and started the way the app does, must
//! answer on its port, then must stop by itself when the app asks, Windows
//! having no signal that does. A cache must serve, once started again, what
//! was written just before that stop.
//!
//! On Windows on Arm64 the catalogue serves the x64 builds, which run under
//! emulation, and MariaDB 11.8 and 12.3 abort there on the TLS key they
//! generate unless the start skips TLS. The x64 runner is the native
//! reference: the same builds start there with TLS.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use super::download::fetch_metadata;
use super::init::{init_mariadb, init_mysql, init_postgresql};
use super::manager::build_command;
use super::model::ServiceType;
use super::shutdown::request::{exits_within, stop_request};
use crate::infra::command::silent_cmd;
use crate::infra::{binary_download_url, create_download_client, extract_archive, pe};

const START_TIMEOUT: Duration = Duration::from_secs(120);

/// How long the bench leaves an engine to stop. The app waits less before it
/// ends the process: what is proven here is that the request is understood.
const STOP_TIMEOUT: Duration = Duration::from_secs(60);

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .expect("a free loopback port")
        .port()
}

/// The server version out of the initial handshake packet: a 4 byte header,
/// the protocol version 10, then the version as a NUL-terminated string.
fn mysql_greeting(port: u16) -> Option<String> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).ok()?;
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .ok()?;
    let mut packet = [0u8; 128];
    let read = stream.read(&mut packet).ok()?;
    if read < 6 || packet[4] != 10 {
        return None;
    }
    let end = packet[5..read].iter().position(|b| *b == 0)? + 5;
    Some(String::from_utf8_lossy(&packet[5..end]).into_owned())
}

async fn install(root: &Path, major: &str, filename: &str, sha256: &str) -> std::path::PathBuf {
    let url = binary_download_url(filename);
    let bytes = create_download_client(600)
        .expect("a download client")
        .get(&url)
        .send()
        .await
        .and_then(|response| response.error_for_status())
        .unwrap_or_else(|e| panic!("{url} must be served: {e}"))
        .bytes()
        .await
        .expect("the archive body");
    assert_eq!(hex::encode(Sha256::digest(&bytes)), sha256, "{url}");
    let archive = root.join(filename);
    std::fs::write(&archive, &bytes).expect("the archive on disk");
    // The app extracts the archive's root directory under the major.
    extract_archive(&archive, root, major, true).expect("the archive must extract")
}

/// What a cache answers to one command.
fn cache_reply(port: u16, command: &str) -> Option<String> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).ok()?;
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .ok()?;
    stream.write_all(format!("{command}\r\n").as_bytes()).ok()?;
    let mut reply = [0u8; 128];
    let read = stream.read(&mut reply).ok()?;
    Some(String::from_utf8_lossy(&reply[..read]).trim().to_string())
}

/// What PostgreSQL answers to an SSL request, `S` or `N`, which the
/// postmaster sends once it accepts connections.
fn postgres_answer(port: u16) -> Option<String> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).ok()?;
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .ok()?;
    stream
        .write_all(&[0, 0, 0, 8, 0x04, 0xd2, 0x16, 0x2f])
        .ok()?;
    let mut answer = [0u8; 1];
    stream.read_exact(&mut answer).ok()?;
    matches!(answer[0], b'S' | b'N').then(|| char::from(answer[0]).to_string())
}

/// What the server on `port` says of itself, once it serves.
fn answer(service_type: ServiceType, port: u16) -> Option<String> {
    match service_type {
        ServiceType::MariaDB | ServiceType::MySQL => mysql_greeting(port),
        ServiceType::PostgreSQL => postgres_answer(port),
        ServiceType::Redis | ServiceType::Valkey => {
            cache_reply(port, "PING").filter(|reply| reply == "+PONG")
        }
    }
}

/// The process of a server, as far as the bench can follow it.
enum Process {
    Child(std::process::Child),
    /// PostgreSQL refuses an administrator, which the user of a hosted
    /// runner is. `pg_ctl` gives those rights up for the server it starts,
    /// and is gone by the time it serves: its cluster says how it ended.
    Cluster,
}

struct Server {
    process: Process,
    port: u16,
    answered: String,
}

/// One build under its own directory, started and stopped as the app does.
struct Build {
    service_type: ServiceType,
    binary_dir: std::path::PathBuf,
    data_dir: std::path::PathBuf,
    log: std::path::PathBuf,
}

impl Build {
    async fn start(&self) -> Result<Server, String> {
        let port = free_port();
        let emulated =
            pe::runs_emulated(&self.binary_dir.join(self.service_type.primary_executable()));
        let config = build_command(
            self.service_type,
            &self.binary_dir,
            &self.data_dir,
            port,
            emulated,
        );
        let mut process = if self.service_type == ServiceType::PostgreSQL {
            let started = self
                .cluster_tool("pg_ctl.exe")
                .args(["start", "-W", "-l"])
                .arg(&self.log)
                .args(["-o", &config.args.join(" ")])
                .status()
                .expect("pg_ctl must run");
            assert!(started.success(), "pg_ctl start: {started}");
            Process::Cluster
        } else {
            Process::Child(
                silent_cmd(&config.executable)
                    .args(&config.args)
                    .envs(config.env_vars)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(std::fs::File::create(&self.log).expect("the server log"))
                    .spawn()
                    .expect("the server must spawn"),
            )
        };
        let started = Instant::now();
        loop {
            if let Some(answered) = answer(self.service_type, port) {
                return Ok(Server {
                    process,
                    port,
                    answered,
                });
            }
            let exited = match &mut process {
                Process::Child(child) => child.try_wait().expect("the server status").is_some(),
                Process::Cluster => false,
            };
            if exited || started.elapsed() > START_TIMEOUT {
                self.end(&mut process);
                return Err(format!("did not answer on {port}:\n{}", self.output()));
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }

    /// One of PostgreSQL's own programs, on the cluster of this build.
    fn cluster_tool(&self, program: &str) -> std::process::Command {
        let mut command = silent_cmd(self.binary_dir.join("bin").join(program));
        command
            .env("LC_ALL", "C")
            .arg("-D")
            .arg(&self.data_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
    }

    /// Whether the cluster records a clean stop, which an ended server
    /// leaves `in production`.
    fn cluster_is_shut_down(&self) -> bool {
        let read = self
            .cluster_tool("pg_controldata.exe")
            .stdout(Stdio::piped())
            .output()
            .expect("pg_controldata must run");
        String::from_utf8_lossy(&read.stdout)
            .lines()
            .filter_map(|line| line.strip_prefix("Database cluster state:"))
            .any(|state| state.trim() == "shut down")
    }

    /// Ends a server that did not start or stop as asked.
    fn end(&self, process: &mut Process) {
        match process {
            Process::Child(child) => {
                let _ = child.kill();
                let _ = child.wait();
            }
            Process::Cluster => {
                let _ = self
                    .cluster_tool("pg_ctl.exe")
                    .args(["stop", "-m", "immediate"])
                    .status();
            }
        }
    }

    /// Waits for a server asked to stop, an error saying how it ended.
    fn stopped(&self, process: &mut Process) -> Result<(), String> {
        match process {
            Process::Child(child) => {
                if !exits_within(child, STOP_TIMEOUT) {
                    return Err("still runs".into());
                }
                let status = child.wait().expect("the exit status");
                if status.success() {
                    Ok(())
                } else {
                    Err(format!("exited on {status}"))
                }
            }
            Process::Cluster => {
                let deadline = Instant::now() + STOP_TIMEOUT;
                while !self.cluster_is_shut_down() {
                    if Instant::now() >= deadline {
                        return Err("left no clean stop in its cluster".into());
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                Ok(())
            }
        }
    }

    /// Asks the server to stop, as the app does.
    fn stop(&self, server: &mut Server) -> Result<(), String> {
        let asked = Instant::now();
        stop_request(
            self.service_type,
            &self.binary_dir,
            &self.data_dir,
            server.port,
        )
        .send()
        .map_err(|e| format!("could not be asked to stop: {e}"))?;
        if let Err(how) = self.stopped(&mut server.process) {
            self.end(&mut server.process);
            return Err(format!(
                "did not stop when asked, it {how}:\n{}",
                self.output()
            ));
        }
        println!(
            "[bench] {:?} stopped in {:?}",
            self.service_type,
            asked.elapsed()
        );
        Ok(())
    }

    fn output(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }

    /// Starts, writes, stops, and for a cache reads the write back from a
    /// second start.
    async fn round_trip(&self, latest: &str) -> Result<(), String> {
        let mut server = self.start().await?;
        println!(
            "[bench] {:?} {latest} answered {}",
            self.service_type, server.answered
        );
        let is_cache = matches!(self.service_type, ServiceType::Redis | ServiceType::Valkey);
        let is_mariadb = self.service_type == ServiceType::MariaDB;
        // MariaDB 10 prefixes its version with 5.5.5- for old clients.
        let greeting = server.answered.trim_start_matches("5.5.5-");
        let expected = !is_mariadb || greeting.starts_with(latest);
        let wrong = format!("answered as {greeting}");
        if is_cache && cache_reply(server.port, "SET bench written").as_deref() != Some("+OK") {
            return Err("did not take a write".into());
        }
        self.stop(&mut server)?;
        if !expected {
            return Err(wrong);
        }
        if is_cache {
            let mut again = self.start().await?;
            let read = cache_reply(again.port, "GET bench");
            self.stop(&mut again)?;
            if read.as_deref() != Some("$7\r\nwritten") {
                return Err(format!(
                    "lost the last write at its stop, it answers {read:?}"
                ));
            }
        }
        Ok(())
    }
}

#[tokio::test]
#[ignore = "downloads and starts the published datastore builds"]
async fn each_published_datastore_starts_answers_and_stops_when_asked() {
    assert_eq!(
        std::env::var("FADOGEN_SERVICE_FIXTURES").as_deref(),
        Ok("1")
    );

    crate::infra::paths::init_fixture_app_data_dir();
    let metadata = fetch_metadata().await.expect("the services metadata");
    let number = |major: &str| major.parse::<u32>().unwrap_or(0);
    let mut builds = Vec::new();
    for service_type in [
        ServiceType::MariaDB,
        ServiceType::MySQL,
        ServiceType::PostgreSQL,
        ServiceType::Redis,
        ServiceType::Valkey,
    ] {
        let Some(published) = metadata.get(service_type.as_str()) else {
            // Valkey alone has no Windows build.
            assert_eq!(service_type, ServiceType::Valkey, "not published");
            continue;
        };
        let mut majors: Vec<_> = published.iter().collect();
        majors.sort_by_key(|(major, _)| number(major));
        assert!(!majors.is_empty(), "{service_type:?} has no major");
        if service_type != ServiceType::MariaDB {
            majors.drain(..majors.len() - 1);
        }
        builds.extend(
            majors
                .into_iter()
                .map(|(major, build)| (service_type, major, build)),
        );
    }

    // Every build runs before the verdict, so one failure does not hide
    // whether the others start and stop.
    let mut failures = Vec::new();
    for (service_type, major, published) in builds {
        let root = tempfile::tempdir().expect("a temp dir");
        let binary_dir = install(root.path(), major, &published.filename, &published.sha256).await;
        let data_dir = root.path().join("data");
        std::fs::create_dir_all(&data_dir).expect("the data dir");
        let name = service_type.display_name();
        match service_type {
            ServiceType::MariaDB => init_mariadb(name, &binary_dir, &data_dir).await,
            ServiceType::MySQL => init_mysql(name, &binary_dir, &data_dir).await,
            ServiceType::PostgreSQL => init_postgresql(name, &binary_dir, &data_dir).await,
            ServiceType::Redis | ServiceType::Valkey => Ok(()),
        }
        .unwrap_or_else(|e| panic!("{name} {major} must initialize: {e}"));

        let server = binary_dir.join(service_type.primary_executable());
        println!(
            "[bench] {name} {} machine {:#06x?} emulated {}",
            published.latest,
            pe::machine(&server).expect("the server image"),
            pe::runs_emulated(&server)
        );
        let build = Build {
            service_type,
            binary_dir,
            data_dir,
            log: root.path().join("server.log"),
        };
        if let Err(failure) = build.round_trip(&published.latest).await {
            failures.push(format!("{name} {} {failure}", published.latest));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}
