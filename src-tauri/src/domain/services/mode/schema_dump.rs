//! The Laravel schema dump, loaded into a pod's empty database (issue #153).
//!
//! `migrate` loads `database/schema/<connection>-schema.sql` itself when no
//! migration has run, by calling `psql`, `mysql` or `mariadb` from the PHP
//! process. The PHP member carries none of them (ADR 0015), so Fadogen loads
//! the dump in the database member instead, where every client lives, and
//! `migrate` then finds the rows of its `migrations` table and only runs
//! what came after the dump.

use std::path::{Path, PathBuf};

use crate::domain::services::error::{Result, ServiceError};
use crate::domain::units::catalog::{self, DatabaseEngine, ProjectDatabase};
use crate::infra::podman::PodmanPort;
use crate::shared::shell::{Script, shell_quote};

use super::copy_due::CopyMember;
use super::database;
use super::member_wait::{self, Settled, Unsettled};
use super::projects::ProjectPod;

/// What a project tree offers `migrate` for one connection name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SchemaDump {
    /// No dump for this connection.
    Absent,
    /// The plain SQL dump `schema:dump` writes, which Fadogen loads.
    Sql(PathBuf),
    /// A `pg_restore` archive, which Laravel prefers over the SQL form and
    /// Fadogen does not load: a load of the SQL beside it would give the
    /// database a schema `migrate` itself would never have chosen.
    Archive,
}

/// The dump Laravel's `MigrateCommand::schemaPath` would pick for
/// `connection` under `tree`: the `.dump` whenever it exists, then the
/// `.sql` when it is a file, the tests Laravel 12 applies in that order.
pub fn choose(tree: &Path, connection: &str) -> SchemaDump {
    // `DB_CONNECTION` is project data: only a plain file name may reach
    // the filesystem.
    if connection.is_empty()
        || connection == "."
        || connection == ".."
        || connection.contains(['/', '\\', '\0'])
    {
        return SchemaDump::Absent;
    }
    let directory = tree.join("database").join("schema");
    if directory.join(format!("{connection}-schema.dump")).exists() {
        return SchemaDump::Archive;
    }
    let sql = directory.join(format!("{connection}-schema.sql"));
    if sql.is_file() {
        SchemaDump::Sql(sql)
    } else {
        SchemaDump::Absent
    }
}

/// The script the database member runs, the dump inside it: it waits for
/// the server, counts the tables of the project's database, and loads the
/// dump only when there are none. Everything runs as the project's own
/// login, so the loaded objects are the project's, and nothing any client
/// says reaches standard output, where the host would read it.
///
/// Exits 10 when the server never answers, 20 when the count fails, 30 when
/// the load fails, 31 when a broken load of the mysql family could not be
/// emptied again. Says `kept` when the database already had a table, and
/// `loaded` once the dump went in.
pub(super) fn load_script(database: &ProjectDatabase, dump: &[u8]) -> Result<Script> {
    let mut script = database::application_client(database)?;
    let count = match database.engine {
        DatabaseEngine::PostgreSql => {
            "SELECT count(*) FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON \
             n.oid = c.relnamespace WHERE c.relkind IN ('r', 'p', 'f') AND n.nspname NOT IN \
             ('pg_catalog', 'information_schema') AND n.nspname !~ '^pg_';"
        }
        DatabaseEngine::MariaDb | DatabaseEngine::MySql => {
            "SELECT COUNT(*) FROM information_schema.tables WHERE table_schema = DATABASE();"
        }
    };
    script
        .var("COUNT_SQL", count)?
        .var("DUMP", encode(dump))?
        .line("set -eu")
        .line(database::WAIT_READY)
        .line("tables=$(printf '%s' \"$COUNT_SQL\" | app \"$DB_PASSWORD\" 2>/dev/null) || exit 20")
        .line("[ \"$tables\" = 0 ] || { echo kept; exit 0; }")
        .line("umask 077")
        .line("dump=$(mktemp)")
        .line("trap 'rm -f \"$dump\"' EXIT")
        .line("printf '%s\\n' \"$DUMP\" | base64 -d > \"$dump\"");
    match database.engine {
        // The session role the reconciliation gives the login makes the
        // owner role create every object, as it does for `migrate`, and the
        // single transaction leaves a dump that breaks nothing behind.
        DatabaseEngine::PostgreSql => {
            script.line(
                "app \"$DB_PASSWORD\" --single-transaction < \"$dump\" >/dev/null 2>&1 || exit 30",
            );
        }
        // Each statement commits on its own here. The database was found
        // without a table, so what a broken load leaves is the load's own,
        // and the database is emptied again for the next pass to retry.
        DatabaseEngine::MariaDb | DatabaseEngine::MySql => {
            let name = database::mysql_identifier(&database.database);
            script.var(
                "RESET_SQL",
                format!("DROP DATABASE {name}; CREATE DATABASE {name};"),
            )?;
            script.line(
                "app \"$DB_PASSWORD\" < \"$dump\" >/dev/null 2>&1 || { printf '%s' \"$RESET_SQL\" \
                 | app \"$DB_PASSWORD\" >/dev/null 2>&1 || exit 31; exit 30; }",
            );
        }
    }
    script.line("echo loaded");
    Ok(script)
}

/// What one pass did with a project's schema dump.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Load {
    /// Nothing to load here: a pod switched off, a project with no Laravel
    /// connection, no SQL dump for it, or a member stopped by hand.
    NotDue,
    /// The database already had a table and was left as it was.
    Kept,
    /// The dump went into the empty database.
    Loaded,
}

/// Loads the project's schema dump into its database member when that
/// database has no table (issue #153). Runs after the gesture's data copy,
/// which empties and refills the member and would erase a schema loaded
/// before it, and at every pass of the post-gesture boundary, since a
/// database emptied by hand is only filled again by a later pass.
pub async fn load_into_member(podman: &impl PodmanPort, pod: &ProjectPod) -> Result<Load> {
    let (true, Some(database), Some(connection)) = (
        pod.enabled,
        pod.database.as_ref(),
        pod.schema_connection.as_deref(),
    ) else {
        return Ok(Load::NotDue);
    };
    let SchemaDump::Sql(path) = choose(&pod.path, connection) else {
        return Ok(Load::NotDue);
    };
    let failure = |detail: &str| ServiceError::SchemaLoadFailed {
        name: pod.slug.clone(),
        detail: detail.to_string(),
    };
    let dump = std::fs::read(&path).map_err(|_| failure("the dump could not be read"))?;
    database::validate(database)?;
    // Nothing proves the member runs: the identity reconciliation reads it
    // only when its receipt is stale, and the copy only when one is due.
    let container = catalog::project_database_container_name(&pod.slug);
    let service = format!("{container}.service");
    let bound = pod.member_start_timeout(CopyMember::Database);
    match member_wait::settled(podman, &service, bound).await {
        Ok(Settled::Active) => {}
        // Stopped by hand: the next pass that finds it running loads it.
        Ok(Settled::Inactive) => return Ok(Load::NotDue),
        Ok(Settled::Failed) => return Err(failure("the database member failed to start")),
        Err(Unsettled::TimedOut(bound)) => {
            return Err(failure(&Unsettled::still_activating(
                "the database member",
                bound,
            )));
        }
        Err(Unsettled::Unobserved | Unsettled::Indeterminate) => {
            return Err(failure("the database member's activity could not be read"));
        }
    }
    let script = load_script(database, &dump)?;
    let output = podman
        .exec_script(&shell_quote(&container), &script)
        .await
        .map_err(|_| failure("the database member could not be reached"))?;
    // The phase is one of a few fixed sentences, never what a client said:
    // its errors can echo whole statements of the dump.
    let phase = match (output.code, output.stdout.trim()) {
        (Some(0), "loaded") => return Ok(Load::Loaded),
        (Some(0), "kept") => return Ok(Load::Kept),
        (Some(10), _) => "the database did not answer",
        (Some(20), _) => "the tables of the database could not be counted",
        (Some(30), _) => "the dump failed, and the database was left without a table",
        (Some(31), _) => "the dump failed halfway, and the database could not be emptied again",
        _ => "the load ended without saying what it did",
    };
    Err(failure(phase))
}

/// The dump in base64, wrapped at 76 columns as `base64` itself writes it.
fn encode(dump: &[u8]) -> String {
    use base64::Engine;
    // Each 57-byte block encodes to 76 characters without intermediate padding.
    let mut encoded = String::new();
    for block in dump.chunks(57) {
        if !encoded.is_empty() {
            encoded.push('\n');
        }
        base64::engine::general_purpose::STANDARD.encode_string(block, &mut encoded);
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::services::php::model::PhpConfig;
    use crate::infra::podman::{
        CommandOutput,
        fake::{PodmanCall, ScriptedPodman},
    };

    const DUMP: &[u8] =
        b"CREATE TABLE users (id INT);\nINSERT INTO migrations VALUES (1, 'x', 1);\n";

    /// A switched-on Laravel pod on PostgreSQL whose tree carries
    /// `files` under `database/schema`.
    fn pod_with(files: &[&str]) -> (tempfile::TempDir, ProjectPod) {
        let tree = tree_with(files);
        for file in files {
            std::fs::write(tree.path().join("database/schema").join(file), DUMP).unwrap();
        }
        let pod = ProjectPod {
            project_id: "ab123456".into(),
            slug: "app".into(),
            path: tree.path().to_path_buf(),
            mount: crate::domain::services::mode::projects::ProjectMount::resolve(
                crate::domain::services::mode::engine::Platform::current(),
                tree.path(),
                &tree.path().join("public"),
            )
            .unwrap(),
            server: crate::domain::projects::server::ProjectServer::Php,
            php_config: PhpConfig::default(),
            image: catalog::frankenphp_image("8.4").unwrap(),
            container_port: 18080,
            enabled: true,
            octane: false,
            replayed_off: false,
            volume_key: "ab123456".into(),
            database: Some(database(DatabaseEngine::PostgreSql)),
            schema_connection: Some("pgsql".into()),
            cache: None,
            typesense: false,
            typesense_member: None,
            s3_endpoint: None,
            garage_member: None,
            reverb: None,
        };
        (tree, pod)
    }

    fn output(code: i32, stdout: &str) -> CommandOutput {
        CommandOutput {
            code: Some(code),
            stdout: stdout.into(),
            stderr: String::new(),
        }
    }

    #[tokio::test]
    async fn an_empty_database_of_a_running_member_receives_the_dump() {
        let (_tree, pod) = pod_with(&["pgsql-schema.sql"]);
        let podman = ScriptedPodman::new()
            .ssh_output(output(0, "active\n"))
            .ssh_output(output(0, "loaded\n"));

        assert_eq!(load_into_member(&podman, &pod).await.unwrap(), Load::Loaded);

        let calls = podman.calls();
        assert_eq!(calls.len(), 2, "{calls:?}");
        let PodmanCall::Ssh { command, .. } = &calls[0] else {
            panic!("{calls:?}")
        };
        assert_eq!(
            command.join(" "),
            "systemctl --user is-active fadogen-app-db.service"
        );
        let PodmanCall::Ssh {
            command,
            stdin: Some(stdin),
        } = &calls[1]
        else {
            panic!("{calls:?}")
        };
        // The SQL and the credentials travel on standard input alone.
        assert_eq!(
            command,
            &["podman", "exec", "-i", "'fadogen-app-db'", "sh", "-s"]
        );
        assert!(!command.join(" ").contains("app-secret"));
        let script = String::from_utf8(stdin.clone()).unwrap();
        assert_eq!(carried_dump(&script), DUMP);
    }

    #[tokio::test]
    async fn a_database_with_a_table_is_kept() {
        let (_tree, pod) = pod_with(&["pgsql-schema.sql"]);
        let podman = ScriptedPodman::new()
            .ssh_output(output(0, "active\n"))
            .ssh_output(output(0, "kept\n"));
        assert_eq!(load_into_member(&podman, &pod).await.unwrap(), Load::Kept);
    }

    #[tokio::test]
    async fn nothing_reaches_the_member_when_no_load_is_due() {
        // An unscripted call would panic: each case reads no member at all.
        let (_off_tree, mut off) = pod_with(&["pgsql-schema.sql"]);
        off.enabled = false;
        let (_bare_tree, bare) = pod_with(&[]);
        let (_archive_tree, archive) = pod_with(&["pgsql-schema.dump", "pgsql-schema.sql"]);
        let (_symfony_tree, mut symfony) = pod_with(&["pgsql-schema.sql"]);
        symfony.schema_connection = None;
        let (_other_tree, mut other) = pod_with(&["pgsql-schema.sql"]);
        other.schema_connection = Some("mysql".into());
        let (_no_db_tree, mut no_database) = pod_with(&["pgsql-schema.sql"]);
        no_database.database = None;
        for pod in [off, bare, archive, symfony, other, no_database] {
            let podman = ScriptedPodman::new();
            assert_eq!(load_into_member(&podman, &pod).await.unwrap(), Load::NotDue);
            assert!(podman.calls().is_empty());
        }
    }

    #[tokio::test]
    async fn a_member_stopped_by_hand_is_left_for_a_later_pass() {
        let (_tree, pod) = pod_with(&["pgsql-schema.sql"]);
        let podman = ScriptedPodman::new().ssh_output(output(3, "inactive\n"));
        assert_eq!(load_into_member(&podman, &pod).await.unwrap(), Load::NotDue);
        assert_eq!(podman.calls().len(), 1, "never exec in a stopped member");
    }

    #[tokio::test]
    async fn a_failed_member_is_named_under_the_project() {
        let (_tree, pod) = pod_with(&["pgsql-schema.sql"]);
        let podman = ScriptedPodman::new().ssh_output(output(3, "failed\n"));
        let error = load_into_member(&podman, &pod).await.unwrap_err();
        assert!(
            matches!(&error, ServiceError::SchemaLoadFailed { name, .. } if name == "app"),
            "{error}"
        );
        assert_eq!(podman.calls().len(), 1);
    }

    #[tokio::test]
    async fn a_failed_load_surfaces_a_fixed_phase_and_never_what_the_client_said() {
        for (code, phase) in [
            (10, "the database did not answer"),
            (20, "the tables of the database could not be counted"),
            (
                30,
                "the dump failed, and the database was left without a table",
            ),
            (
                31,
                "the dump failed halfway, and the database could not be emptied again",
            ),
        ] {
            let (_tree, pod) = pod_with(&["pgsql-schema.sql"]);
            let mut failed = output(code, "");
            failed.stderr = "ERROR: syntax error at CREATE TABLE users app-secret".into();
            let podman = ScriptedPodman::new()
                .ssh_output(output(0, "active\n"))
                .ssh_output(failed);
            let error = load_into_member(&podman, &pod).await.unwrap_err();
            let ServiceError::SchemaLoadFailed { name, detail } = &error else {
                panic!("{error}")
            };
            assert_eq!(name, "app");
            assert_eq!(detail, phase);
            assert!(!error.to_string().contains("users"));
            assert!(!error.to_string().contains("secret"));
        }
    }

    fn database(engine: DatabaseEngine) -> ProjectDatabase {
        ProjectDatabase {
            engine,
            image: catalog::database_image(engine, catalog::highest_database_major(engine))
                .unwrap(),
            port: if engine == DatabaseEngine::PostgreSql {
                5432
            } else {
                3306
            },
            database: "app".into(),
            username: "app_user".into(),
            password: "app-secret".into(),
            administrator_password: "admin-secret".into(),
            options: vec![],
            url_scheme: None,
        }
    }

    const ENGINES: [DatabaseEngine; 3] = [
        DatabaseEngine::MariaDb,
        DatabaseEngine::MySql,
        DatabaseEngine::PostgreSql,
    ];

    /// The script as the member's shell reads it.
    fn text(script: &Script) -> String {
        String::from_utf8(script.render()).expect("the script is text")
    }

    /// The dump the script carries in its `DUMP` variable, decoded back.
    fn carried_dump(script: &str) -> Vec<u8> {
        use base64::Engine;
        let body = script
            .split_once("\nDUMP='")
            .and_then(|(_, rest)| rest.split_once('\''))
            .expect("a DUMP variable")
            .0
            .replace('\n', "");
        base64::engine::general_purpose::STANDARD
            .decode(body)
            .unwrap()
    }

    /// The line of the script that loads the decoded dump.
    fn load_line(script: &str) -> &str {
        script
            .lines()
            .find(|line| line.contains("< \"$dump\""))
            .expect("the load reads the decoded file")
    }

    #[test]
    fn base64_lines_have_padding_only_at_the_end() {
        use base64::Engine;
        for size in [0, 1, 56, 57, 58, 114, 115] {
            let bytes = vec![0xA5; size];
            let encoded = encode(&bytes);
            assert!(!encoded.ends_with('\n'));
            assert!(encoded.lines().all(|line| line.len() <= 76));
            assert_eq!(
                encoded.replace('\n', ""),
                base64::engine::general_purpose::STANDARD.encode(bytes)
            );
        }
    }

    #[test]
    fn the_dump_loads_under_the_project_login_and_never_the_administrator() {
        for engine in ENGINES {
            let db = database(engine);
            let script = text(&load_script(&db, b"CREATE TABLE users (id INT);\n").unwrap());
            assert!(
                load_line(&script).starts_with("app \"$DB_PASSWORD\""),
                "{engine:?}: {script}"
            );
            assert!(script.contains("DB_USERNAME='app_user'\n"), "{engine:?}");
            assert!(!script.contains("admin-secret"), "{engine:?}");
            assert!(!script.contains("--protocol=socket"), "{engine:?}");
            assert!(!script.contains("_fadogen_admin"), "{engine:?}");
        }
    }

    #[test]
    fn the_load_stops_at_the_first_error() {
        let postgres =
            text(&load_script(&database(DatabaseEngine::PostgreSql), b"SELECT 1;\n").unwrap());
        assert!(postgres.contains("ON_ERROR_STOP=1"));
        assert!(
            load_line(&postgres).contains("--single-transaction"),
            "a dump that breaks leaves the database empty: {postgres}"
        );
        for engine in [DatabaseEngine::MariaDb, DatabaseEngine::MySql] {
            // The batch client of the mysql family stops at the first error
            // unless it is told to go on.
            let script = text(&load_script(&database(engine), b"SELECT 1;\n").unwrap());
            assert!(!script.contains("--force"), "{engine:?}");
        }
    }

    #[test]
    fn a_database_with_a_table_is_left_before_any_load() {
        for engine in ENGINES {
            let script = text(&load_script(&database(engine), b"SELECT 1;\n").unwrap());
            let count = script
                .find("tables=$(")
                .unwrap_or_else(|| panic!("{engine:?}: no count in {script}"));
            let kept = script.find("echo kept").expect("a kept exit");
            let load = script.find("base64 -d").expect("a load");
            assert!(count < kept && kept < load, "{engine:?}: {script}");
            assert!(script.contains("[ \"$tables\" = 0 ] || { echo kept; exit 0; }"));
        }
        let postgres = text(&load_script(&database(DatabaseEngine::PostgreSql), b"").unwrap());
        assert!(postgres.contains("pg_catalog.pg_class"), "{postgres}");
        let mysql = text(&load_script(&database(DatabaseEngine::MySql), b"").unwrap());
        assert!(
            mysql.contains("information_schema.tables WHERE table_schema = DATABASE()"),
            "{mysql}"
        );
    }

    #[test]
    fn a_failed_load_leaves_a_database_the_next_pass_loads_again() {
        // PostgreSQL rolls the whole load back. The mysql family commits
        // each statement, so the database the load found empty is emptied
        // again: left with the tables created before the failure, it would
        // read as filled, and no later pass would ever load it.
        let postgres = text(&load_script(&database(DatabaseEngine::PostgreSql), b"").unwrap());
        assert!(!postgres.contains("DROP DATABASE"), "{postgres}");
        for engine in [DatabaseEngine::MariaDb, DatabaseEngine::MySql] {
            let mut db = database(engine);
            db.database = "a`b".into();
            let script = text(&load_script(&db, b"").unwrap());
            assert!(
                script.contains(&format!(
                    "RESET_SQL={}\n",
                    shell_quote("DROP DATABASE `a``b`; CREATE DATABASE `a``b`;")
                )),
                "{engine:?}: {script}"
            );
            assert!(
                load_line(&script).ends_with(
                    ">/dev/null 2>&1 || { printf '%s' \"$RESET_SQL\" | app \"$DB_PASSWORD\" \
                     >/dev/null 2>&1 || exit 31; exit 30; }"
                ),
                "{engine:?}: {script}"
            );
        }
    }

    #[test]
    fn the_server_is_waited_for_over_tcp_first() {
        for engine in ENGINES {
            let script = text(&load_script(&database(engine), b"").unwrap());
            let ready = script
                .lines()
                .find(|line| line.starts_with("ready() { "))
                .expect("a readiness probe");
            assert!(ready.contains("127.0.0.1"), "{engine:?}: {ready}");
            let wait = script.find("until ready;").expect("a wait");
            assert!(wait < script.find("tables=$(").unwrap(), "{engine:?}");
            assert!(script.contains("|| exit 10;"));
        }
    }

    #[test]
    fn the_dump_travels_as_a_value_and_nothing_reaches_the_shell_as_code() {
        // A dump is project data: nothing of it may run as a command, and a
        // database name carrying a quote must stay one value.
        let dump = b"INSERT INTO t VALUES ('$(touch /pwned)');\nFADOGEN_SCHEMA\n`id`\n\0\xff";
        for engine in ENGINES {
            let mut db = database(engine);
            db.database = "it's $(app)".into();
            let script = text(&load_script(&db, dump).unwrap());
            assert_eq!(carried_dump(&script), dump, "{engine:?}");
            assert!(!script.contains("touch /pwned"), "{engine:?}");
            assert!(
                script.contains(&format!("DB_DATABASE={}\n", shell_quote("it's $(app)"))),
                "{engine:?}"
            );
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn an_empty_database_receives_the_dump_byte_for_byte_under_a_real_shell() {
        // Every client is a fake on the PATH: it answers `0` to the count
        // and keeps what the load hands it. The dump and the name are as
        // hostile as a project can make them, and nothing of them runs.
        let dump: &[u8] = b"INSERT INTO t VALUES ('$(touch WITNESS)');\n`touch WITNESS`\n\xff";
        for engine in ENGINES {
            let dir = tempfile::tempdir().unwrap();
            let bin = dir.path().join("bin");
            std::fs::create_dir(&bin).unwrap();
            let client = format!(
                "#!/bin/sh\ncat > \"{dir}/stdin\"\nif grep -q 'COUNT\\|count' \"{dir}/stdin\"; \
                 then echo 0; else mv \"{dir}/stdin\" \"{dir}/loaded\"; fi\n",
                dir = dir.path().display()
            );
            for program in ["psql", "mariadb", "mysql"] {
                crate::shared::test_exec::write_executable(&bin.join(program), &client, 0o755);
            }
            for program in ["pg_isready", "mariadb-admin", "mysqladmin"] {
                crate::shared::test_exec::write_executable(
                    &bin.join(program),
                    "#!/bin/sh\n",
                    0o755,
                );
            }
            let mut db = database(engine);
            db.database = "it's $(touch WITNESS)".into();
            db.password = "p'w `touch WITNESS`".into();
            let script = load_script(&db, dump).unwrap();
            let output = tokio::process::Command::new("sh")
                .arg("-c")
                .arg(text(&script))
                .current_dir(dir.path())
                .env(
                    "PATH",
                    format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()),
                )
                .output()
                .await
                .unwrap();
            assert!(output.status.success(), "{engine:?}: {output:?}");
            assert_eq!(String::from_utf8_lossy(&output.stdout), "loaded\n");
            assert_eq!(std::fs::read(dir.path().join("loaded")).unwrap(), dump);
            assert!(!dir.path().join("WITNESS").exists(), "{engine:?}");
        }
    }

    #[test]
    fn no_client_says_anything_the_host_would_read() {
        for engine in ENGINES {
            let script = text(&load_script(&database(engine), b"").unwrap());
            let tables = script.lines().find(|l| l.starts_with("tables=$(")).unwrap();
            assert!(tables.contains("2>/dev/null"), "{tables}");
            assert!(
                load_line(&script).contains(" < \"$dump\" >/dev/null 2>&1 || "),
                "{script}"
            );
        }
    }

    fn tree_with(files: &[&str]) -> tempfile::TempDir {
        let tree = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tree.path().join("database/schema")).unwrap();
        for file in files {
            std::fs::write(tree.path().join("database/schema").join(file), "").unwrap();
        }
        tree
    }

    #[test]
    fn each_connection_name_picks_its_own_sql_dump() {
        let tree = tree_with(&["pgsql-schema.sql", "mysql-schema.sql", "mariadb-schema.sql"]);
        for connection in ["pgsql", "mysql", "mariadb"] {
            assert_eq!(
                choose(tree.path(), connection),
                SchemaDump::Sql(
                    tree.path()
                        .join("database/schema")
                        .join(format!("{connection}-schema.sql"))
                )
            );
        }
    }

    #[test]
    fn a_connection_without_its_dump_has_none() {
        // The dump is named after the connection, never after the engine:
        // a MariaDB project reads `mariadb-schema.sql`, not the MySQL one.
        let tree = tree_with(&["mysql-schema.sql"]);
        assert_eq!(choose(tree.path(), "mariadb"), SchemaDump::Absent);
        let bare = tempfile::tempdir().unwrap();
        assert_eq!(choose(bare.path(), "pgsql"), SchemaDump::Absent);
    }

    #[test]
    fn an_archive_wins_over_the_sql_dump_and_is_not_loaded() {
        let tree = tree_with(&["pgsql-schema.dump", "pgsql-schema.sql"]);
        assert_eq!(choose(tree.path(), "pgsql"), SchemaDump::Archive);
        let alone = tree_with(&["pgsql-schema.dump"]);
        assert_eq!(choose(alone.path(), "pgsql"), SchemaDump::Archive);
    }

    #[test]
    fn a_connection_name_never_leaves_the_schema_directory() {
        // `DB_CONNECTION` is project data, and only a plain file name may
        // reach the filesystem.
        let tree = tree_with(&["pgsql-schema.sql"]);
        std::fs::write(tree.path().join("database/x-schema.sql"), "").unwrap();
        for connection in ["", ".", "..", "../x", "a/b", "a\\b", "nul\0"] {
            assert_eq!(choose(tree.path(), connection), SchemaDump::Absent);
        }
    }

    #[test]
    fn a_directory_named_like_a_dump_is_not_one() {
        let tree = tree_with(&[]);
        std::fs::create_dir(tree.path().join("database/schema/pgsql-schema.sql")).unwrap();
        assert_eq!(choose(tree.path(), "pgsql"), SchemaDump::Absent);
    }
}
