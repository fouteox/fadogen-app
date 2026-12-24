use super::scripts::administrator;
use super::*;
use crate::domain::services::mode::Platform;
use crate::domain::units::catalog;
use crate::infra::podman::{CommandOutput, Machine};
use std::process::Stdio;
use tokio::io::AsyncWriteExt;

struct DisposableDatabase {
    name: String,
}

impl Drop for DisposableDatabase {
    fn drop(&mut self) {
        // A failing test leaves the server's own account in its output,
        // the member being gone once the test ends.
        if std::thread::panicking()
            && let Ok(logs) = std::process::Command::new("podman")
                .args(["logs", "--tail", "80", &self.name])
                .output()
        {
            eprintln!(
                "{} server log:\n{}{}",
                self.name,
                String::from_utf8_lossy(&logs.stdout),
                String::from_utf8_lossy(&logs.stderr)
            );
        }
        let _ = std::process::Command::new("podman")
            .args(["rm", "--force", "--volumes", &self.name])
            .output();
    }
}

impl PodmanPort for DisposableDatabase {
    fn channel(&self) -> crate::infra::podman::Channel {
        crate::infra::podman::Channel::Machine
    }
    async fn client_version(&self) -> crate::infra::podman::Result<Option<String>> {
        unreachable!()
    }
    async fn wsl_status(
        &self,
    ) -> crate::infra::podman::Result<Option<crate::infra::podman::WslStatus>> {
        unreachable!()
    }
    async fn user_systemd(
        &self,
    ) -> crate::infra::podman::Result<Option<crate::infra::podman::UserSystemd>> {
        unreachable!()
    }
    async fn default_machine_user_mode_networking(
        &self,
    ) -> crate::infra::podman::Result<Option<bool>> {
        unreachable!()
    }
    async fn list_machines(&self) -> crate::infra::podman::Result<Vec<Machine>> {
        unreachable!()
    }
    async fn init_default_machine(&self) -> crate::infra::podman::Result<()> {
        unreachable!()
    }
    async fn start_default_machine(&self) -> crate::infra::podman::Result<()> {
        unreachable!()
    }
    async fn stop_default_machine(&self) -> crate::infra::podman::Result<()> {
        unreachable!()
    }
    async fn ssh(
        &self,
        _: &[&str],
        _: Option<&Script>,
    ) -> crate::infra::podman::Result<CommandOutput> {
        unreachable!()
    }
    async fn exec_script(
        &self,
        _: &str,
        script: &Script,
    ) -> crate::infra::podman::Result<CommandOutput> {
        let mut child = tokio::process::Command::new("podman")
            .args(["exec", "-i", &self.name, "sh", "-s"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let mut input = child.stdin.take().unwrap();
        input.write_all(&script.render()).await?;
        input.shutdown().await?;
        drop(input);
        Ok(child.wait_with_output().await?.into())
    }
}

async fn app_query(
    container: &DisposableDatabase,
    db: &ProjectDatabase,
    sql: &str,
) -> CommandOutput {
    let mut script = application_client(db).unwrap();
    script.var("SQL", sql).unwrap();
    script.line("printf '%s' \"$SQL\" | app \"$DB_PASSWORD\"");
    run_script(container, &script).await
}

/// The identity a disposable member of `engine` starts under, its
/// administrator bootstrapped from `dir`.
fn disposable_identity(dir: &Path, engine: DatabaseEngine) -> ProjectDatabase {
    let major = catalog::highest_database_major(engine);
    ProjectDatabase {
        administrator_password: administrator_password(dir, "qualification", "test", engine, major)
            .unwrap(),
        engine,
        image: catalog::database_image(engine, major).unwrap(),
        port: if engine == DatabaseEngine::PostgreSql {
            5432
        } else {
            3306
        },
        database: "first_db".into(),
        username: "first_user".into(),
        password: "first_password".into(),
        options: vec![],
        url_scheme: None,
        foreign_url: false,
    }
}

/// Starts the pinned image of `db` the way its member Unit does, with no
/// network: every client of these tests runs inside it.
async fn start_member(db: &ProjectDatabase) -> DisposableDatabase {
    let engine = db.engine;
    let php_config = crate::domain::services::php::model::PhpConfig::default();
    let spec = catalog::ProjectPodSpec {
        slug: "qualification",
        path: "/tmp",
        webroot: "/tmp/public",
        server: crate::domain::projects::server::ProjectServer::Php,
        application_image: catalog::frankenphp_image("8.4").unwrap(),
        php_config,
        container_port: 18080,
        enabled: true,
        octane: false,
        volume_key: "test",
        host: Platform::MACOS_ARM64.pod_host(),
        database: Some(db),
        cache: None,
        typesense: false,
        typesense_member: None,
        s3_endpoint: None,
        garage_member: None,
        reverb: None,
    };
    let (_, unit) = catalog::project_database(&spec).unwrap();
    let container = DisposableDatabase {
        name: format!("fadogen-database-test-{}", uuid::Uuid::new_v4().simple()),
    };
    let mut command = tokio::process::Command::new("podman");
    command.args([
        "run",
        "--detach",
        "--network",
        "none",
        "--name",
        &container.name,
    ]);
    for env in unit.environment {
        command.args(["--env", &env.key]).env(&env.key, &env.value);
    }
    command.arg(unit.image.reference());
    if let Some(exec) = unit.exec {
        command.args(exec.split_whitespace());
    }
    let output = command.output().await.unwrap();
    assert!(
        output.status.success(),
        "starting {engine:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    container
}

/// What the administrator's client answers to a bare query, its stderr
/// included, for the message of a failed reconciliation.
async fn admin_answer(container: &DisposableDatabase, db: &ProjectDatabase) -> CommandOutput {
    let mut script = application_client(db).unwrap();
    script.append(administrator(db).unwrap());
    script.line("printf 'SELECT 1;\\n' | admin");
    run_script(container, &script).await
}

/// Runs `script` in the member, as the load does.
async fn run_script(container: &DisposableDatabase, script: &Script) -> CommandOutput {
    container.exec_script("", script).await.unwrap()
}

mod schema;
/// Run only on an ephemeral CI host. Uses Podman to exercise the exact
/// OCI images and SQL; the production transport remains PodmanPort.
#[tokio::test]
#[ignore = "requires an explicitly isolated Podman host; CI runs it"]
async fn pinned_images_reconcile_credentials_without_losing_data() {
    assert_eq!(
        std::env::var("FADOGEN_DISPOSABLE_DATABASE_TESTS").as_deref(),
        Ok("1")
    );
    for engine in [
        DatabaseEngine::MariaDb,
        DatabaseEngine::MySql,
        DatabaseEngine::PostgreSql,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut db = disposable_identity(dir.path(), engine);
        let container = start_member(&db).await;
        if let Err(e) = reconcile(&container, "unused", &db).await {
            let answer = admin_answer(&container, &db).await;
            panic!("{engine:?}: {e}\nadministrator: {answer:?}");
        }
        assert!(
            app_query(
                &container,
                &db,
                "CREATE TABLE durable (value INTEGER); INSERT INTO durable VALUES (42);"
            )
            .await
            .success()
        );
        let original = db.clone();

        // Reuse the initialized volume after a real server restart.
        let output = tokio::process::Command::new("podman")
            .args(["restart", &container.name])
            .output()
            .await
            .unwrap();
        assert!(output.status.success());
        db.username = "next_user".into();
        db.password = "q'uote\\and$dollar`space !".into();
        reconcile(&container, "unused", &db)
            .await
            .unwrap_or_else(|e| panic!("{engine:?} user change: {e}"));
        let migrations = app_query(&container, &db, "ALTER TABLE durable ADD COLUMN extra INTEGER; INSERT INTO durable (value) VALUES (43); SELECT SUM(value) FROM durable;").await;
        assert!(
            migrations.success(),
            "{engine:?} migration: {}",
            migrations.stderr
        );
        assert!(migrations.stdout.contains("85"));
        assert!(
            app_query(&container, &original, "SELECT * FROM durable;")
                .await
                .success(),
            "old account remains"
        );

        let previous_identity = db.clone();
        db.password = "another-password".into();
        reconcile(&container, "unused", &db).await.unwrap();
        assert!(
            !app_query(&container, &previous_identity, "SELECT 1;")
                .await
                .success(),
            "{engine:?}: wrong password must fail over TCP"
        );
        db.database = "second_db".into();
        reconcile(&container, "unused", &db).await.unwrap();
        assert!(
            app_query(&container, &db, "CREATE TABLE fresh (id INTEGER);")
                .await
                .success()
        );
        assert!(
            app_query(&container, &original, "SELECT * FROM durable;")
                .await
                .success(),
            "old database remains"
        );

        if engine == DatabaseEngine::PostgreSql {
            db.database = "postgres".into();
            reconcile(&container, "unused", &db).await.unwrap();
            assert!(
                app_query(
                    &container,
                    &db,
                    "CREATE TABLE bootstrap_database_migration (id INTEGER);"
                )
                .await
                .success(),
                "the existing bootstrap database must permit application migrations"
            );
        }

        if engine == DatabaseEngine::PostgreSql {
            for name in ["host=127.0.0.1 port=1", "postgresql://127.0.0.1:1/x"] {
                db.database = name.into();
                reconcile(&container, "unused", &db).await.unwrap();
                let result = app_query(&container, &db, "SELECT current_database();").await;
                assert!(result.success());
                assert_eq!(result.stdout.trim(), name, "dbname must be literal");
            }
            db.username = "slash\\and\"quote".into();
            db.password.clear();
            reconcile(&container, "unused", &db).await.unwrap();
            assert!(app_query(&container, &db, "SELECT 1;").await.success());
        }

        // Root is an ordinary project login over numeric loopback; the
        // independent socket administrator must survive its rotations.
        db.username = "root".into();
        db.password.clear();
        reconcile(&container, "unused", &db)
            .await
            .unwrap_or_else(|e| panic!("{engine:?} empty root: {e}"));
        db.password = "root-updated".into();
        reconcile(&container, "unused", &db).await.unwrap();
        let mut wrong = db.clone();
        wrong.password = "wrong".into();
        assert!(
            !app_query(&container, &wrong, "SELECT 1;").await.success(),
            "{engine:?}: passwordless-to-password must revoke trust"
        );
    }
}
