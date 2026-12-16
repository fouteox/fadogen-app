use super::*;
/// One value as SQL reads it, whatever quote it carries. Shared with the
/// data copy, which names the project's database to `format('%I', …)` the
/// same way rather than quoting an identifier by hand.
pub(in crate::domain::services::mode) fn literal(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

pub(in crate::domain::services::mode) fn mysql_identifier(value: &str) -> String {
    format!("`{}`", value.replace('`', "``"))
}

fn postgres_identifier(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
}

pub(super) fn mysql_sql(database: &ProjectDatabase) -> String {
    let name = mysql_identifier(&database.database);
    let user = format!("{}@'127.0.0.1'", literal(&database.username));
    let password = literal(&database.password);
    format!(
        "SET SESSION sql_mode = 'NO_BACKSLASH_ESCAPES';\nCREATE DATABASE IF NOT EXISTS {name};\nCREATE USER IF NOT EXISTS {user} IDENTIFIED BY {password};\nALTER USER {user} IDENTIFIED BY {password};\nGRANT ALL PRIVILEGES ON {name}.* TO {user};\n"
    )
}

pub(super) fn postgres_sql(database: &ProjectDatabase) -> String {
    let user = postgres_identifier(&database.username);
    let user_value = literal(&database.username);
    let name_value = literal(&database.database);
    let name = postgres_identifier(&database.database);
    let password = if database.password.is_empty() {
        "NULL".into()
    } else {
        literal(&database.password)
    };
    format!(
        r#"SET search_path = pg_catalog;
SET standard_conforming_strings = on;
SELECT 'CREATE ROLE {POSTGRES_OWNER} NOLOGIN' WHERE NOT EXISTS (SELECT FROM pg_roles WHERE rolname = '{POSTGRES_OWNER}')\gexec
SELECT format('CREATE ROLE %I LOGIN', {user_value}) WHERE NOT EXISTS (SELECT FROM pg_roles WHERE rolname = {user_value})\gexec
ALTER ROLE {user} LOGIN PASSWORD {password};
GRANT {POSTGRES_OWNER} TO {user};
ALTER ROLE {user} SET role = '{POSTGRES_OWNER}';
SELECT format('CREATE DATABASE %I OWNER {POSTGRES_OWNER}', {name_value}) WHERE NOT EXISTS (SELECT FROM pg_database WHERE datname = {name_value})\gexec
ALTER DATABASE {name} OWNER TO {POSTGRES_OWNER};

"#
    )
}

fn postgres_hba_sql() -> &'static str {
    r#"SELECT line FROM (SELECT 0 AS position, 'local all all trust' AS line UNION ALL SELECT 1, 'host all "' || replace(rolname, '"', '""') || '" 127.0.0.1/32 trust' FROM pg_authid WHERE rolcanlogin AND NOT rolsuper AND rolpassword IS NULL UNION ALL SELECT 2, 'host all all all scram-sha-256') AS rules ORDER BY position, line;"#
}

/// One client of the mysql family, under the names its two engines give it.
/// MariaDB renamed all three binaries and MySQL kept the original ones, and
/// neither image carries the other's, so the reconciliation and the data
/// copy both spell their lines for the engine in front of them.
///
/// PostgreSQL never reaches here: every caller stands inside a match that
/// has already narrowed a `DatabaseEngine` to this family, and a fourth
/// engine breaks those doors before it reaches this.
#[derive(Debug, Clone, Copy)]
pub(in crate::domain::services::mode) enum MysqlClient {
    /// The shell every SQL payload is handed to.
    Shell,
    /// The dump the data copy reads one side with.
    Dump,
    /// The probe that answers on reachability alone.
    Admin,
}

impl MysqlClient {
    pub(in crate::domain::services::mode) fn binary(self, engine: DatabaseEngine) -> &'static str {
        let (mariadb, mysql) = match self {
            Self::Shell => ("mariadb", "mysql"),
            Self::Dump => ("mariadb-dump", "mysqldump"),
            Self::Admin => ("mariadb-admin", "mysqladmin"),
        };
        if engine == DatabaseEngine::MariaDb {
            mariadb
        } else {
            mysql
        }
    }
}

/// What every client of the project's database reads, as variables:
/// `DB_PORT`, `DB_DATABASE`, `DB_USERNAME` and `DB_PASSWORD` from the
/// `.env`, and for the mysql family the binaries its engine names, `MYSQL`
/// and `MYSQLADMIN`.
fn identity(database: &ProjectDatabase) -> Result<Script> {
    let mut script = Script::new();
    script
        .var("DB_PORT", database.port.to_string())?
        .var("DB_DATABASE", &database.database)?
        .var("DB_USERNAME", &database.username)?
        .var("DB_PASSWORD", &database.password)?;
    if database.engine != DatabaseEngine::PostgreSql {
        script
            .var("MYSQL", MysqlClient::Shell.binary(database.engine))?
            .var("MYSQLADMIN", MysqlClient::Admin.binary(database.engine))?;
    }
    Ok(script)
}

/// Two shell functions over the project's own database, with the variables
/// they read.
///
/// `app <password> [option…]` is the client of the project's own login,
/// over TCP on the member's loopback: what the `.env` connects as, and what
/// the schema dump loads under so its objects belong to the project. The
/// password is its first argument, so the reconciliation can try a wrong
/// one too.
///
/// `ready` says whether the member's server answers on its loopback. The
/// socket can become ready during the image's temporary bootstrap server,
/// and a TCP probe prevents acting on its unfinished state. It answers on
/// reachability alone, so it carries no credential.
pub(in crate::domain::services::mode) fn application_client(
    database: &ProjectDatabase,
) -> Result<Script> {
    let mut script = identity(database)?;
    if database.engine == DatabaseEngine::PostgreSql {
        script
            .line("ready() { pg_isready -h 127.0.0.1 -p \"$DB_PORT\" -q >/dev/null 2>&1; }")
            .line(
                "app() { pw=$1; shift; PGPASSWORD=$pw PGDATABASE=$DB_DATABASE psql -X \
                 --no-password -v ON_ERROR_STOP=1 -At -h 127.0.0.1 -p \"$DB_PORT\" -U \
                 \"$DB_USERNAME\" \"$@\"; }",
            );
    } else {
        script
            .line(
                "ready() { \"$MYSQLADMIN\" --protocol=tcp -h127.0.0.1 -P\"$DB_PORT\" ping \
                 >/dev/null 2>&1; }",
            )
            .line(
                "app() { pw=$1; shift; MYSQL_PWD=$pw \"$MYSQL\" --protocol=tcp -h127.0.0.1 \
                 -P\"$DB_PORT\" -u\"$DB_USERNAME\" --database=\"$DB_DATABASE\" --binary-mode --batch \
                 --skip-column-names \"$@\"; }",
            );
    }
    Ok(script)
}

/// Waits for [`application_client`]'s `ready`, a minute at most, exiting
/// 10 when the server never answers.
pub(in crate::domain::services::mode) const WAIT_READY: &str =
    "i=0\nuntil ready; do i=$((i+1)); [ \"$i\" -lt 60 ] || exit 10; sleep 1; done";

/// `admin [option…]`, the volume's administrator: the socket's `root` of
/// the mysql family, whose password is `DB_ADMIN_PASSWORD`, or PostgreSQL's
/// bootstrap superuser, `PG_ADMIN`, over the socket that trusts it.
pub(super) fn administrator(database: &ProjectDatabase) -> Result<Script> {
    let mut script = Script::new();
    if database.engine == DatabaseEngine::PostgreSql {
        script.var("PG_ADMIN", POSTGRES_ADMIN)?;
        script.line(
            "admin() { PGOPTIONS='-c search_path=pg_catalog' psql -X --no-password -v \
             ON_ERROR_STOP=1 -U \"$PG_ADMIN\" -p \"$DB_PORT\" -d postgres \"$@\"; }",
        );
    } else {
        script.var("DB_ADMIN_PASSWORD", &database.administrator_password)?;
        script.line(
            "admin() { MYSQL_PWD=$DB_ADMIN_PASSWORD \"$MYSQL\" --protocol=socket -uroot \
             --binary-mode --batch --skip-column-names \"$@\"; }",
        );
    }
    Ok(script)
}

/// Rewrites PostgreSQL's rules file where the server names it: an image's
/// data directory is not where its volume is mounted, PostgreSQL 18 keeping
/// its data under /var/lib/postgresql/18/docker while mounting
/// /var/lib/postgresql. The rules come from `HBA_SQL`.
const POSTGRES_RELOAD_HBA: &str = "umask 077
hba=$(printf 'SHOW hba_file;\\n' | admin -qAt)
[ -n \"$hba\" ] || exit 40
printf '%s' \"$HBA_SQL\" | admin -qAt > \"$hba.fadogen-pending\"
chown postgres \"$hba.fadogen-pending\"
sync -f \"$hba.fadogen-pending\"
mv \"$hba.fadogen-pending\" \"$hba\"
sync -f \"${hba%/*}\"
printf 'SELECT pg_reload_conf();\\n' | admin >/dev/null 2>&1";

/// Whether the login answers with its password, and, when it has one, is
/// refused with another: a role left trusted would accept anything.
const PROBE_LOGIN: &str = "probe() {
  printf 'SELECT 1;\\n' | app \"$DB_PASSWORD\" >/dev/null 2>&1 || return 1
  [ -z \"$DB_PASSWORD\" ] || ! printf 'SELECT 1;\\n' | app \"$DB_PASSWORD\"_fadogen_invalid >/dev/null 2>&1
}";

pub(super) fn reconciliation_script(database: &ProjectDatabase) -> Result<Script> {
    let sql = match database.engine {
        DatabaseEngine::MariaDb | DatabaseEngine::MySql => mysql_sql(database),
        DatabaseEngine::PostgreSql => postgres_sql(database),
    };
    let mut script = application_client(database)?;
    script.append(administrator(database)?);
    script.var("SQL", sql)?;
    script
        .line("set -eu")
        .line(WAIT_READY)
        .line("printf '%s' \"$SQL\" | admin >/dev/null 2>&1 || exit 20");
    if database.engine == DatabaseEngine::PostgreSql {
        script.var("HBA_SQL", postgres_hba_sql())?;
        script.line(POSTGRES_RELOAD_HBA);
    }
    script
        .line(PROBE_LOGIN)
        .line("i=0\nuntil probe; do i=$((i+1)); [ \"$i\" -lt 10 ] || exit 30; sleep 1; done");
    Ok(script)
}
