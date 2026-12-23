use super::super::copy_bench::{CopyBench, MEMBER_START_TIMEOUT, exec_in, silent_emitter};
use super::*;
use crate::domain::units::catalog::{self, ProjectDatabase};
use crate::infra::podman::CommandOutput;

/// One of the bench's two servers, addressed as its own superuser over
/// its own socket: the catalog keeps the member's administrator off TCP,
/// and the stand-in answers there too, so the bench never depends on how
/// either image resolves a remote host.
struct Admin<'a> {
    container: &'a str,
    engine: DatabaseEngine,
    user: &'a str,
    /// Empty for the stand-in, which plays a Fadogen installation.
    password: &'a str,
    port: u16,
}

impl Admin<'_> {
    /// The variables every script of this server reads: its port, its
    /// user and password, and the clients of its engine.
    fn variables(&self) -> Script {
        let mut script = Script::new();
        script
            .var("PORT", self.port.to_string())
            .unwrap()
            .var("ADMIN_USER", self.user)
            .unwrap()
            .var("ADMIN_PASSWORD", self.password)
            .unwrap()
            .var("CLIENT", MysqlClient::Shell.binary(self.engine))
            .unwrap()
            .var("ADMIN_CLIENT", MysqlClient::Admin.binary(self.engine))
            .unwrap();
        script
    }

    /// Runs `sql` on `database`, or on the maintenance database of the
    /// engine when there is none yet.
    async fn run(&self, database: Option<&str>, sql: &str) -> CommandOutput {
        let mut script = self.variables();
        script
            .var("DATABASE", database.unwrap_or_default())
            .unwrap()
            .var("SQL", sql)
            .unwrap();
        match self.engine {
            DatabaseEngine::PostgreSql => script.line(
                "printf '%s' \"$SQL\" | PGDATABASE=\"${DATABASE:-postgres}\" psql -X \
                     --no-password -v ON_ERROR_STOP=1 -At -p \"$PORT\" -U \"$ADMIN_USER\"",
            ),
            DatabaseEngine::MariaDb | DatabaseEngine::MySql => script.line(
                "printf '%s' \"$SQL\" | MYSQL_PWD=\"$ADMIN_PASSWORD\" \"$CLIENT\" \
                     --protocol=socket -u\"$ADMIN_USER\" --binary-mode --batch \
                     --skip-column-names ${DATABASE:+\"--database=$DATABASE\"}",
            ),
        };
        exec_in(self.container, &script).await
    }

    /// Waits over TCP, not the socket: the socket answers during the
    /// image's temporary bootstrap server, which serves no network.
    async fn wait_ready(&self) {
        let mut probe = self.variables();
        match self.engine {
            DatabaseEngine::PostgreSql => {
                probe.line("pg_isready -q -d postgres -h 127.0.0.1 -p \"$PORT\"")
            }
            DatabaseEngine::MariaDb | DatabaseEngine::MySql => {
                probe.line("\"$ADMIN_CLIENT\" --protocol=tcp -h127.0.0.1 -P\"$PORT\" ping")
            }
        };
        for _ in 0..60 {
            if exec_in(self.container, &probe).await.success() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
        panic!("{} never became ready", self.container);
    }

    /// The independent answer both sides must agree on. The mysql
    /// family has a checksum of its own; PostgreSQL has none, so it is
    /// asked for the count of its rows, their summed length and a digest
    /// of them in key order, which is what the bench of 2026-09-15
    /// compared.
    async fn fingerprint(&self, database: &str, table: &str) -> String {
        let sql = match self.engine {
            DatabaseEngine::PostgreSql => format!(
                "SELECT count(*) || ' ' || coalesce(sum(length(t::text)), 0) || ' ' || \
                     coalesce(md5(string_agg(t::text, '|' ORDER BY t.id)), '') FROM \"{table}\" AS t;"
            ),
            DatabaseEngine::MariaDb | DatabaseEngine::MySql => {
                format!("CHECKSUM TABLE `{table}` EXTENDED;")
            }
        };
        let output = self.run(Some(database), &sql).await;
        assert!(
            output.success(),
            "fingerprint in {}: {}",
            self.container,
            output.stderr
        );
        let printed = output.stdout.trim().to_string();
        assert!(!printed.is_empty(), "an empty fingerprint proves nothing");
        printed
    }
}

/// Runs `sql` in the project's database as one login, the way a project on
/// the host connects: over TCP on the loopback of the server's container,
/// with the password it holds.
async fn as_login(
    container: &str,
    database: &ProjectDatabase,
    password: &str,
    sql: &str,
) -> CommandOutput {
    let mut script = Script::new();
    script
        .var("PORT", database.port.to_string())
        .unwrap()
        .var("LOGIN", &database.username)
        .unwrap()
        .var("PASSWORD", password)
        .unwrap()
        .var("DATABASE", &database.database)
        .unwrap()
        .var("SQL", sql)
        .unwrap();
    if database.engine == DatabaseEngine::PostgreSql {
        script.line(
            "printf '%s' \"$SQL\" | PGPASSWORD=$PASSWORD PGDATABASE=$DATABASE psql -X -q \
             --no-password -v ON_ERROR_STOP=1 -At -h 127.0.0.1 -p \"$PORT\" -U \"$LOGIN\"",
        );
    } else {
        script
            .var("CLIENT", MysqlClient::Shell.binary(database.engine))
            .unwrap()
            .line(
                "printf '%s' \"$SQL\" | MYSQL_PWD=$PASSWORD \"$CLIENT\" --protocol=tcp \
                 -h127.0.0.1 -P\"$PORT\" -u\"$LOGIN\" --database=\"$DATABASE\" --batch \
                 --skip-column-names",
            );
    }
    exec_in(container, &script).await
}

/// The bench's network and the names its two servers take.
fn start_bench(slug: &str, suffix: &str) -> CopyBench {
    CopyBench::start(
        catalog::project_database_container_name(slug),
        suffix,
        format!("fadogen-copy-{suffix}"),
    )
}

/// A password no other run shares.
fn fresh_password() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

/// The project's database as the catalog renders it for a member, and
/// as the project's `.env` names it.
fn bench_database(
    engine: DatabaseEngine,
    major: &str,
    port: u16,
    administrator_password: &str,
) -> ProjectDatabase {
    ProjectDatabase {
        administrator_password: administrator_password.to_string(),
        engine,
        image: catalog::database_image(engine, major).unwrap(),
        port,
        database: "app".into(),
        username: "app".into(),
        password: fresh_password(),
        options: vec![],
        url_scheme: None,
        foreign_url: false,
    }
}

/// The member, exactly as the catalog renders it for a project. Its
/// administrator travels through this process's own environment, never
/// on the command line.
async fn start_member(bench: &CopyBench, slug: &str, database: &ProjectDatabase) {
    let spec = catalog::ProjectPodSpec {
        slug,
        path: "/tmp",
        webroot: "/tmp/public",
        server: crate::domain::projects::server::ProjectServer::Php,
        application_image: catalog::frankenphp_image("8.4").unwrap(),
        php_config: crate::domain::services::php::model::PhpConfig::default(),
        container_port: 18080,
        enabled: true,
        octane: false,
        volume_key: "test",
        host: Platform::MACOS_ARM64.pod_host(),
        database: Some(database),
        cache: None,
        typesense: false,
        typesense_member: None,
        s3_endpoint: None,
        garage_member: None,
        reverb: None,
    };
    let (_, unit) = catalog::project_database(&spec).unwrap();
    let mut command = tokio::process::Command::new("podman");
    command.args([
        "run",
        "--detach",
        "--network",
        &bench.network,
        "--name",
        &bench.member,
    ]);
    for env in unit.environment {
        command.args(["--env", &env.key]).env(&env.key, &env.value);
    }
    command.arg(unit.image.reference());
    if let Some(exec) = unit.exec {
        command.args(exec.split_whitespace());
    }
    assert!(command.output().await.unwrap().status.success());
}

/// The stand-in for the project's native instance: same engine and
/// major, initialized the way Fadogen initializes the one it installs,
/// a passwordless superuser named `root`, trusted over the network the
/// member reaches it on, as gvproxy makes the real one look local.
async fn start_native(bench: &CopyBench, engine: DatabaseEngine, major: &str, port: u16) {
    let environment = match engine {
        DatabaseEngine::PostgreSql => vec![
            format!("POSTGRES_USER={NATIVE_ADMINISTRATOR}"),
            "POSTGRES_HOST_AUTH_METHOD=trust".to_string(),
            "POSTGRES_DB=postgres".to_string(),
            format!("PGPORT={port}"),
        ],
        DatabaseEngine::MariaDb => vec![
            "MARIADB_ALLOW_EMPTY_ROOT_PASSWORD=1".to_string(),
            "MARIADB_ROOT_HOST=%".to_string(),
            format!("MYSQL_TCP_PORT={port}"),
        ],
        // The real one is initialized by `mysqld --initialize-insecure`,
        // which leaves root passwordless but creates it for `localhost`
        // alone; the stand-in opens it to the network the member reaches
        // it on, which is the one thing this bench cannot prove of the
        // installed server.
        DatabaseEngine::MySql => vec![
            "MYSQL_ALLOW_EMPTY_PASSWORD=1".to_string(),
            "MYSQL_ROOT_HOST=%".to_string(),
            format!("MYSQL_TCP_PORT={port}"),
        ],
    };
    let mut command = tokio::process::Command::new("podman");
    command.args([
        "run",
        "--detach",
        "--network",
        &bench.network,
        "--name",
        &bench.native,
    ]);
    for variable in &environment {
        command.args(["--env", variable]);
    }
    command.arg(catalog::database_image(engine, major).unwrap().reference());
    assert!(command.output().await.unwrap().status.success());
}

/// The backup of one direction, which a landed copy must not leave.
fn backup_of(slug: &str, engine: DatabaseEngine, major: &str, direction: &str) -> String {
    format!(
        "fadogen-{slug}-test-{}{major}-data.{direction}.sql.gz",
        catalog::database_engine_key(engine)
    )
}

mod extensions;
mod mysql;
mod postgres;
