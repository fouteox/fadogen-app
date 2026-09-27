//! The Laravel schema dump, loaded into a pod's empty database (issue #153).
//!
//! `migrate` loads `database/schema/<connection>-schema.sql` itself when no
//! migration has run, by calling `psql`, `mysql` or `mariadb` from the PHP
//! process. The PHP member carries none of them (ADR 0015), so Fadogen loads
//! the dump in the database member instead, where every client lives, and
//! `migrate` then finds the rows of its `migrations` table and only runs
//! what came after the dump.

use std::path::{Path, PathBuf};

use crate::domain::servers::provisioning::shell_quote;
use crate::domain::services::error::{Result, ServiceError};
use crate::domain::units::catalog::{self, DatabaseEngine, ProjectDatabase};
use crate::infra::podman::PodmanPort;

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
pub(super) fn load_script(database: &ProjectDatabase, dump: &[u8]) -> String {
    let client = database::application_client(database, &database.password);
    let (count, load, failed) = match database.engine {
        // The session role the reconciliation gives the login makes the
        // owner role create every object, as it does for `migrate`, and the
        // single transaction leaves a dump that breaks nothing behind.
        DatabaseEngine::PostgreSql => (
            "SELECT count(*) FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON \
             n.oid = c.relnamespace WHERE c.relkind IN ('r', 'p', 'f') AND n.nspname NOT IN \
             ('pg_catalog', 'information_schema') AND n.nspname !~ '^pg_';",
            format!("{client} --single-transaction"),
            "exit 30".to_string(),
        ),
        // Each statement commits on its own here. The database was found
        // without a table, so what a broken load leaves is the load's own,
        // and the database is emptied again for the next pass to retry.
        DatabaseEngine::MariaDb | DatabaseEngine::MySql => {
            let name = database::mysql_identifier(&database.database);
            (
                "SELECT COUNT(*) FROM information_schema.tables WHERE table_schema = DATABASE();",
                client.clone(),
                format!(
                    "{{ printf '%s' {} | {client} >/dev/null 2>&1 || exit 31; exit 30; }}",
                    shell_quote(&format!("DROP DATABASE {name}; CREATE DATABASE {name};"))
                ),
            )
        }
    };
    // The heredoc's delimiter cannot appear in its body, which carries the
    // base64 alphabet alone, and `FADOGEN_SCHEMA` has an underscore.
    format!(
        "set -eu\nready() {{ {ready} >/dev/null 2>&1; }}\ni=0\nuntil ready; do i=$((i+1)); \
         [ \"$i\" -lt 60 ] || exit 10; sleep 1; done\n\
         tables=$(printf '%s' {count} | {client} 2>/dev/null) || exit 20\n\
         [ \"$tables\" = 0 ] || {{ echo kept; exit 0; }}\n\
         umask 077\ndump=$(mktemp)\ntrap 'rm -f \"$dump\"' EXIT\n\
         base64 -d > \"$dump\" <<'FADOGEN_SCHEMA'\n{encoded}\nFADOGEN_SCHEMA\n\
         {load} < \"$dump\" >/dev/null 2>&1 || {failed}\necho loaded\n",
        ready = database::tcp_ready(database),
        count = shell_quote(count),
        encoded = encode(dump),
    )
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
    let service = format!(
        "{}.service",
        catalog::project_database_container_name(&pod.slug)
    );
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
    let output = podman
        .exec_with_input(
            &shell_quote(&catalog::project_database_container_name(&pod.slug)),
            &["sh", "-s"],
            load_script(database, &dump).as_bytes(),
        )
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
    log::warn!("[Mode] Schema dump of {} not loaded: {phase}", pod.slug);
    Err(failure(phase))
}

/// The dump in base64, wrapped at 76 columns as `base64` itself writes it.
fn encode(dump: &[u8]) -> String {
    use base64::Engine;
    let encoded = base64::engine::general_purpose::STANDARD.encode(dump);
    encoded
        .as_bytes()
        .chunks(76)
        .map(|line| std::str::from_utf8(line).expect("base64 is ASCII"))
        .collect::<Vec<_>>()
        .join("\n")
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
            webroot: tree.path().join("public"),
            php_version: "8.4".into(),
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

    /// The body of the script's heredoc, decoded back.
    fn carried_dump(script: &str) -> Vec<u8> {
        use base64::Engine;
        let body = script
            .split_once("<<'FADOGEN_SCHEMA'\n")
            .and_then(|(_, rest)| rest.split_once("\nFADOGEN_SCHEMA\n"))
            .expect("a heredoc")
            .0
            .replace('\n', "");
        base64::engine::general_purpose::STANDARD
            .decode(body)
            .unwrap()
    }

    #[test]
    fn the_dump_loads_under_the_project_login_and_never_the_administrator() {
        for engine in ENGINES {
            let db = database(engine);
            let script = load_script(&db, b"CREATE TABLE users (id INT);\n");
            let login = database::application_client(&db, &db.password);
            assert!(script.contains(&login), "{engine:?}: {script}");
            assert!(!script.contains("admin-secret"), "{engine:?}");
            assert!(!script.contains("--protocol=socket"), "{engine:?}");
            assert!(!script.contains("_fadogen_admin"), "{engine:?}");
        }
    }

    #[test]
    fn the_load_stops_at_the_first_error() {
        let postgres = load_script(&database(DatabaseEngine::PostgreSql), b"SELECT 1;\n");
        assert!(postgres.contains("ON_ERROR_STOP=1"));
        assert!(
            postgres.contains("--single-transaction"),
            "a dump that breaks leaves the database empty: {postgres}"
        );
        for engine in [DatabaseEngine::MariaDb, DatabaseEngine::MySql] {
            // The batch client of the mysql family stops at the first error
            // unless it is told to go on.
            let script = load_script(&database(engine), b"SELECT 1;\n");
            assert!(!script.contains("--force"), "{engine:?}");
        }
    }

    #[test]
    fn a_database_with_a_table_is_left_before_any_load() {
        for engine in ENGINES {
            let script = load_script(&database(engine), b"SELECT 1;\n");
            let count = script
                .find("tables=$(")
                .unwrap_or_else(|| panic!("{engine:?}: no count in {script}"));
            let kept = script.find("echo kept").expect("a kept exit");
            let load = script.find("base64 -d").expect("a load");
            assert!(count < kept && kept < load, "{engine:?}: {script}");
            assert!(script.contains("[ \"$tables\" = 0 ] || { echo kept; exit 0; }"));
        }
        let postgres = load_script(&database(DatabaseEngine::PostgreSql), b"");
        assert!(postgres.contains("pg_catalog.pg_class"), "{postgres}");
        let mysql = load_script(&database(DatabaseEngine::MySql), b"");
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
        let postgres = load_script(&database(DatabaseEngine::PostgreSql), b"");
        assert!(!postgres.contains("DROP DATABASE"), "{postgres}");
        for engine in [DatabaseEngine::MariaDb, DatabaseEngine::MySql] {
            let mut db = database(engine);
            db.database = "a`b".into();
            let script = load_script(&db, b"");
            let load = script.lines().find(|l| l.contains("< \"$dump\"")).unwrap();
            assert!(
                load.ends_with(&format!(
                    ">/dev/null 2>&1 || {{ printf '%s' {} | {} >/dev/null 2>&1 || exit 31; exit 30; }}",
                    shell_quote("DROP DATABASE `a``b`; CREATE DATABASE `a``b`;"),
                    database::application_client(&db, &db.password)
                )),
                "{engine:?}: {load}"
            );
        }
    }

    #[test]
    fn the_server_is_waited_for_over_tcp_first() {
        for engine in ENGINES {
            let db = database(engine);
            let script = load_script(&db, b"");
            assert!(
                script.starts_with(&format!(
                    "set -eu\nready() {{ {} >/dev/null 2>&1; }}\n",
                    database::tcp_ready(&db)
                )),
                "{engine:?}: {script}"
            );
            assert!(script.contains("|| exit 10;"));
        }
    }

    #[test]
    fn the_dump_travels_encoded_and_nothing_reaches_the_shell_unquoted() {
        // A dump is project data: nothing of it may close the heredoc or
        // run as a command, and a database name carrying a quote must stay
        // one argument.
        let dump = b"INSERT INTO t VALUES ('$(touch /pwned)');\nFADOGEN_SCHEMA\n`id`\n\0\xff";
        for engine in ENGINES {
            let mut db = database(engine);
            db.database = "it's $(app)".into();
            let script = load_script(&db, dump);
            assert_eq!(carried_dump(&script), dump, "{engine:?}");
            assert!(!script.contains("touch /pwned"), "{engine:?}");
            assert!(script.contains(&shell_quote("it's $(app)")), "{engine:?}");
            // Every line of the heredoc stays short enough for any base64.
            let body = script
                .split_once("<<'FADOGEN_SCHEMA'\n")
                .unwrap()
                .1
                .split_once("\nFADOGEN_SCHEMA\n")
                .unwrap()
                .0;
            assert!(body.lines().all(|line| line.len() <= 76));
        }
    }

    #[test]
    fn no_client_says_anything_the_host_would_read() {
        for engine in ENGINES {
            let script = load_script(&database(engine), b"");
            let tables = script.lines().find(|l| l.starts_with("tables=$(")).unwrap();
            assert!(tables.contains("2>/dev/null"), "{tables}");
            let load = script
                .lines()
                .find(|l| l.contains("< \"$dump\""))
                .expect("the load reads the decoded file");
            assert!(load.contains(" < \"$dump\" >/dev/null 2>&1 || "), "{load}");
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
