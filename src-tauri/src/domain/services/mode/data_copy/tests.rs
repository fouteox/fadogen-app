use std::sync::{Arc, Mutex};

use super::*;
use crate::domain::units::catalog::DatabaseEngine;
use crate::infra::podman::{
    CommandOutput,
    fake::{PodmanCall, ScriptedPodman},
};

/// The start timeout a project member's Unit writes, as a copy into the
/// container is handed it.
const MEMBER_START_TIMEOUT: Option<std::time::Duration> = Some(std::time::Duration::from_secs(90));

fn output(code: i32, stdout: &str) -> CommandOutput {
    CommandOutput {
        code: Some(code),
        stdout: stdout.into(),
        stderr: String::new(),
    }
}

fn member() -> DatabaseMember<'static> {
    DatabaseMember {
        slug: "app",
        volume_key: "ab123456",
        engine: DatabaseEngine::MariaDb,
        major: "11",
        port: 3306,
        database: "app",
        username: "app",
        password: "secret",
        administrator_password: "admin-secret",
    }
}

fn mysql_member() -> DatabaseMember<'static> {
    DatabaseMember {
        engine: DatabaseEngine::MySql,
        major: "9",
        ..member()
    }
}

/// The member of one engine, on the port and the major its own family
/// takes.
fn member_of(engine: DatabaseEngine) -> DatabaseMember<'static> {
    match engine {
        DatabaseEngine::MariaDb => member(),
        DatabaseEngine::MySql => mysql_member(),
        DatabaseEngine::PostgreSql => postgres_member(),
    }
}

/// One script as the port received it: the copy never puts a credential
/// on a command line, so everything it says travels on standard input.
fn script(call: &PodmanCall) -> String {
    match call {
        PodmanCall::Ssh {
            command,
            stdin: Some(stdin),
        } => {
            assert_eq!(
                command,
                &["podman", "exec", "-i", "'fadogen-app-db'", "sh", "-s"],
                "the copy runs in the member, and says nothing on the command line"
            );
            String::from_utf8(stdin.clone()).expect("the script is text")
        }
        other => panic!("expected a script on standard input, got {other:?}"),
    }
}

/// A fake whose member answers `active` to the read a copy into the
/// container starts with.
fn member_running() -> ScriptedPodman {
    ScriptedPodman::new().ssh_output(output(0, "active\n"))
}

fn into_the_container(dir: &Path) -> DataCopy<'_> {
    DataCopy {
        direction: CopyDirection::ToContainer,
        member: member(),
        gateway: "host.containers.internal",
        backup_dir: dir,
        member_start_timeout: MEMBER_START_TIMEOUT,
        spares_a_filled_target: false,
        project_id: "ab123456",
    }
}

fn postgres_member() -> DatabaseMember<'static> {
    DatabaseMember {
        engine: DatabaseEngine::PostgreSql,
        major: "17",
        port: 5432,
        ..member()
    }
}

/// The phases are asserted on their own test; everywhere else the
/// events are noise.
fn silent_emitter() -> EventEmitter {
    Arc::new(|_: &str, _: serde_json::Value| {})
}

/// The plan's inputs for a project whose `.env` names a MariaDB on
/// `env_port`, with `installed` as the machine's native services.
fn native_inputs(env_port: u16, installed: Vec<ServiceVersion>) -> ProjectNativeInputs {
    engine_inputs(DatabaseEngine::MariaDb, "11", env_port, installed)
}

/// The same, for a project whose `.env` names `engine` and whose pod
/// deposited a member of `major`.
fn engine_inputs(
    engine: DatabaseEngine,
    major: &str,
    env_port: u16,
    installed: Vec<ServiceVersion>,
) -> ProjectNativeInputs {
    ProjectNativeInputs {
        project_path: PathBuf::from("/tmp/app"),
        project_id: "ab123456".into(),
        slug: "app".into(),
        volume_key: "ab123456".into(),
        derived: crate::domain::services::mode::env_services::derive_services(
            &format!(
                "DB_CONNECTION={}\nDB_PORT={env_port}\nDB_DATABASE=app\n\
                     DB_USERNAME=app\nDB_PASSWORD=secret\n",
                engine.connection_name()
            ),
            crate::domain::services::mode::env_services::Dialect::Laravel,
        ),
        php_version: "8.4".into(),
        installed,
        deposited_database: Some((engine, major.into())),
        deposited_cache: None,
        copy_due: Default::default(),
        neighbours: vec![],
    }
}

fn installed_mariadb(major: &str, port: u16) -> ServiceVersion {
    installed_service(
        crate::domain::services::datastore::model::ServiceType::MariaDB,
        major,
        port,
    )
}

fn installed_service(
    service_type: crate::domain::services::datastore::model::ServiceType,
    major: &str,
    port: u16,
) -> ServiceVersion {
    ServiceVersion::new(service_type, major, "0.0.0", "sha", port)
}

/// Every event the copy emitted, in order.
type RecordedEvents = Arc<Mutex<Vec<(String, serde_json::Value)>>>;

fn recording_emitter() -> (EventEmitter, RecordedEvents) {
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    let emitter: EventEmitter = Arc::new(move |event: &str, payload: serde_json::Value| {
        sink.lock().unwrap().push((event.to_string(), payload));
    });
    (emitter, events)
}

mod absent_source;
mod clients;
use clients::*;
mod extensions;
mod filled_target;
mod member_start;
mod mysql;
mod native_login;
mod progress;
mod recovery;
mod return_copy;
mod selection;
mod sql;
