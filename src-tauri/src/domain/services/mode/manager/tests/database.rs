use super::*;

/// A project whose `.env` points at a MariaDB on `port`, with a native
/// instance of `major` installed there: the pair ADR 0025 calls the
/// project's native instance.
///
/// Its tree is its own, unlike [`existing_project_path`]: that one is
/// shared by name and outlives the run, so an `.env` left in it would
/// give every other test of that name a database member.
pub(super) async fn project_with_a_native_mariadb(
    pool: &SqlitePool,
    name: &str,
    major: &str,
    port: u16,
) -> crate::domain::projects::Project {
    project_with_a_native_database(
        pool,
        name,
        "mariadb",
        crate::domain::services::datastore::model::ServiceType::MariaDB,
        major,
        port,
    )
    .await
}

/// The same project on a native PostgreSQL.
pub(super) async fn project_with_a_native_postgresql(
    pool: &SqlitePool,
    name: &str,
    major: &str,
    port: u16,
) -> crate::domain::projects::Project {
    project_with_a_native_database(
        pool,
        name,
        "pgsql",
        crate::domain::services::datastore::model::ServiceType::PostgreSQL,
        major,
        port,
    )
    .await
}

pub(super) async fn project_with_a_native_database(
    pool: &SqlitePool,
    name: &str,
    connection: &str,
    service_type: crate::domain::services::datastore::model::ServiceType,
    major: &str,
    port: u16,
) -> crate::domain::projects::Project {
    let path = std::env::temp_dir()
        .join("fadogen-mode-tests")
        .join(format!("{name}-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&path).unwrap();
    std::fs::write(
        path.join(".env"),
        format!(
            "DB_CONNECTION={connection}\nDB_HOST=127.0.0.1\nDB_PORT={port}\nDB_DATABASE={name}\n\
             DB_USERNAME={name}\nDB_PASSWORD=secret\n"
        ),
    )
    .unwrap();
    let project = crate::domain::projects::repository::SqliteProjectRepository::new(pool.clone())
        .create(
            crate::domain::projects::model::CreateProjectRequest {
                name: name.to_string(),
                path: path.to_string_lossy().into_owned(),
                watched_directory_id: None,
                mode: DevMode::Native,
                container_born_on: false,
                octane: false,
            },
            &format!("https://{name}.dev.localhost"),
            "8.4",
        )
        .await
        .expect("create project");
    crate::domain::services::datastore::repository::register_service(
        pool,
        &crate::domain::services::datastore::model::ServiceVersion::new(
            service_type,
            major,
            "0.0.0",
            "sha",
            port,
        ),
    )
    .await
    .unwrap();
    project
}

/// Brings a project with a native MariaDB into the Container mode over
/// `channel` on `platform`, and returns the two scripts of its copy:
/// the save of the member, then the load of the native data.
pub(super) async fn copy_scripts_of_entering(
    pool: SqlitePool,
    channel: Channel,
    platform: Platform,
) -> Vec<String> {
    let (_unit_dir, unit_paths) = test_unit_paths();
    let alpha = project_with_a_native_mariadb(&pool, "copied", "12", 3306).await;
    claim_port(&pool, &alpha.id, 20777).await;
    let podman = ScriptedPodman::on(channel)
        .ssh_output(ok_ssh()) // image exists php
        .ssh_output(ok_ssh()) // image exists mariadb
        .ssh_output(ok_ssh()) // batched deposit
        .ssh_output(ok_ssh()) // daemon-reload
        .ssh_output(ok_ssh()) // restart the pod service
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(0),
            stdout: "active\n".into(),
            stderr: String::new(),
        }) // is-active for the identity reconciliation
        .ssh_output(ok_ssh()) // the identity SQL
        .ssh_output(volumes_created(&alpha.id, "copied", &["mariadb12"])) // the volume the copy will land in is witnessed
        .ssh_output(active()) // the copy reads the member it runs in
        .ssh_output(ok_ssh()) // the native instance holds the database
        .ssh_output(crate::infra::podman::CommandOutput {
            code: Some(0),
            stdout: "H4sIAAAAAAAAA+3BMQ==\n".into(),
            stderr: String::new(),
        }) // the member is saved
        .ssh_output(ok_ssh()); // the native data is loaded into it
    let (emitter, _events) = recording_emitter();
    let lock = tokio::sync::Mutex::new(());
    let mut steps = RecordingProjectSteps::default();

    switch_project(
        &ModeHandles {
            podman: &podman,
            unit_paths: &unit_paths,
            pool: &pool,
            emitter: &emitter,
            mode_switch_lock: &lock,
            platform,
        },
        &alpha.id,
        ProjectTarget::Container(true),
        &mut steps,
    )
    .await
    .expect("the gesture succeeds");

    let calls = podman.calls();
    // The read of the member the copy runs in and the probe of the native
    // instance precede its phases.
    assert_eq!(calls.len(), 12, "{calls:?}");
    calls[10..]
        .iter()
        .map(|call| match call {
            PodmanCall::Ssh {
                command,
                stdin: Some(stdin),
            } => {
                assert_eq!(
                    command[..4],
                    ["podman", "exec", "-i", "'fadogen-copied-db'"]
                );
                String::from_utf8(stdin.clone()).unwrap()
            }
            other => panic!("expected a copy script, got {other:?}"),
        })
        .collect()
}

/// Gives a project's tree the schema dump `schema:dump` writes for its
/// `mariadb` connection.
pub(super) fn dump_schema(project: &crate::domain::projects::Project) {
    let schema = std::path::Path::new(&project.path).join("database/schema");
    std::fs::create_dir_all(&schema).unwrap();
    std::fs::write(
        schema.join("mariadb-schema.sql"),
        "CREATE TABLE users (id INT);\n",
    )
    .unwrap();
}

/// The script of one call, when it is a script pushed into the
/// project's database member.
pub(super) fn member_script(call: &PodmanCall, container: &str) -> Option<String> {
    match call {
        PodmanCall::Ssh {
            command,
            stdin: Some(stdin),
        } if command.len() > 4 && command[..4] == ["podman", "exec", "-i", container] => {
            Some(String::from_utf8(stdin.clone()).unwrap())
        }
        _ => None,
    }
}
