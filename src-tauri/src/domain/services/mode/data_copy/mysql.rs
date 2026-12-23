use super::*;

/// How a client of the mysql family reaches each side, `<side>_side
/// <binary> [option…]`, and how it is probed.
///
/// `MARIADB_ROOT_HOST=localhost`, `MYSQL_ROOT_HOST=localhost` for MySQL,
/// keeps the member's administrator off TCP, so it is reached over the
/// container's own socket with the volume's administrator password, which
/// travels in the environment. The native instance is joined through the
/// host gateway on the very port the project's `.env` names, with the
/// passwordless superuser Fadogen's installation leaves.
const MYSQL_SIDES: &str = "member_side() { program=$1; shift; MYSQL_PWD=$DB_ADMIN_PASSWORD \"$program\" --protocol=socket -u\"$NATIVE_ADMIN\" \"$@\"; }
native_side() { program=$1; shift; \"$program\" --protocol=tcp -h \"$GATEWAY\" -P\"$DB_PORT\" -u\"$NATIVE_ADMIN\" \"$@\"; }
member_ready() { member_side \"$MYSQLADMIN\" ping; }
native_ready() { native_side \"$MYSQLADMIN\" ping; }";

/// The dump of each side of a member of the mysql family: a consistent
/// snapshot of an InnoDB schema, its routines, triggers and events, with
/// binary columns hex-encoded, of the database it carries, selected the way
/// that family spells it.
///
/// MySQL alone is told to leave its GTIDs out, and MariaDB would not
/// understand the option. MySQL runs with GTIDs on out of the box, and
/// `mysqldump` then writes the source server's `GTID_PURGED` into the dump.
/// The two sides of a switch are independent servers, each with a
/// transaction history of its own, and a target refuses identifiers it has
/// already executed: `@@GLOBAL.GTID_PURGED cannot be changed: the added gtid
/// set must not overlap with @@GLOBAL.GTID_EXECUTED`. Unasked for, that
/// kills the way back, the member's dump carries what the first copy poured
/// into it, which is the native side's own history, and the restore from
/// the backup with it, the backup carrying the target's history too.
/// MariaDB writes no GTIDs by default and `mariadb-dump` has no such option.
fn mysql_dumps(engine: DatabaseEngine) -> &'static str {
    if engine == DatabaseEngine::MariaDb {
        "dump_options() { \"$@\" --single-transaction --skip-lock-tables --routines --triggers --events --hex-blob --databases \"$DB_DATABASE\"; }
target_dump() { dump_options target_side \"$MYSQLDUMP\"; }
source_dump() { dump_options source_side \"$MYSQLDUMP\"; }"
    } else {
        "dump_options() { \"$@\" --single-transaction --skip-lock-tables --routines --triggers --events --hex-blob --set-gtid-purged=OFF --databases \"$DB_DATABASE\"; }
target_dump() { dump_options target_side \"$MYSQLDUMP\"; }
source_dump() { dump_options source_side \"$MYSQLDUMP\"; }"
    }
}

/// The variables and functions every script of the mysql family starts with.
fn mysql_frame(copy: &DataCopy<'_>) -> Result<Script> {
    let engine = copy.member.engine;
    let mut script = copy_variables(copy)?;
    script
        .var("DB_ADMIN_PASSWORD", copy.member.administrator_password)?
        .var("MYSQL", MysqlClient::Shell.binary(engine))?
        .var("MYSQLDUMP", MysqlClient::Dump.binary(engine))?
        .var("MYSQLADMIN", MysqlClient::Admin.binary(engine))?
        .line("set -eu")
        .line(WAIT_FOR)
        .line(MYSQL_SIDES)
        .line(sides(copy.direction))
        .line(mysql_dumps(engine))
        .line("target_load() { target_side \"$MYSQL\"; }");
    Ok(script)
}

/// The probe a copy into the container runs before it saves the target:
/// whether the native instance holds the project's database. The name is a
/// literal whatever it carries, the session reading no backslash as an
/// escape.
pub(super) fn mysql_database_probe(copy: &DataCopy<'_>) -> Result<Script> {
    let mut script = mysql_frame(copy)?;
    script
        .var(
            "HOLDS_SQL",
            format!(
                "SET SESSION sql_mode = 'NO_BACKSLASH_ESCAPES';\nSELECT 1 FROM \
                 information_schema.schemata WHERE schema_name = {};\n",
                database::literal(copy.member.database)
            ),
        )?
        .line(
            "source_holds() { printf '%s' \"$HOLDS_SQL\" | source_side \"$MYSQL\" --batch --skip-column-names; }",
        )
        .line("wait_for source_ready")
        .line(SOURCE_PRESENCE);
    if copy.spares_a_filled_target {
        script
            .var(
                "TABLES_SQL",
                format!(
                    "SET SESSION sql_mode = 'NO_BACKSLASH_ESCAPES';\nSELECT COUNT(*) FROM \
                     information_schema.tables WHERE table_schema = {};\n",
                    database::literal(copy.member.database)
                ),
            )?
            .line(
                "target_tables() { printf '%s' \"$TABLES_SQL\" | target_side \"$MYSQL\" --batch --skip-column-names; }",
            )
            .line(TARGET_EMPTINESS);
    }
    Ok(script)
}

/// The login the project's `.env` names, given its database on the native
/// instance.
///
/// It is created under both spellings of the loopback, the address the member
/// knows it by, which is what the definer of a view or a trigger carries, and
/// the name a client over the socket arrives as. A login that is there under
/// any host keeps its password and its hosts, a new account on a closer host
/// would shadow it, and only receives the grant on this database.
///
/// What depends on the instance is prepared from a string, the only form of
/// a condition a client can hand a server outside a stored program. The
/// database name in a grant is a pattern, so the wildcards it carries are
/// escaped: the instance holds the databases of every other project.
fn mysql_login(copy: &DataCopy<'_>) -> String {
    let user = database::literal(copy.member.username);
    let password = database::literal(copy.member.password);
    let create = format!(
        "CREATE USER {user}@'127.0.0.1' IDENTIFIED BY {password}, {user}@'localhost' IDENTIFIED \
         BY {password}"
    );
    let pattern = copy
        .member
        .database
        .replace('\\', "\\\\")
        .replace('_', "\\_")
        .replace('%', "\\%");
    let grant = format!(
        "GRANT ALL PRIVILEGES ON {}.* TO ",
        mysql_identifier(&pattern)
    );
    format!(
        "SET SESSION sql_mode = 'NO_BACKSLASH_ESCAPES', SESSION group_concat_max_len = 65535;\n\
         SELECT IF(COUNT(*) = 0, {create}, 'DO 0') INTO @fadogen_login FROM mysql.user WHERE \
         user = {user} AND host <> '';\n\
         PREPARE fadogen_login FROM @fadogen_login;\nEXECUTE fadogen_login;\n\
         SELECT CONCAT({grant}, GROUP_CONCAT({account}, '@''', REPLACE(host, '''', ''''''), \
         '''')) INTO @fadogen_grant FROM mysql.user WHERE user = {user} AND host <> '';\n\
         PREPARE fadogen_grant FROM @fadogen_grant;\nEXECUTE fadogen_grant;\n",
        create = database::literal(&create),
        grant = database::literal(&grant),
        account = database::literal(&user),
    )
}

/// One phase of the mysql family. Every SQL payload is a variable, handed
/// whole to the client by `printf`: the database name comes from the
/// project's `.env`, which the developer does not always write themselves,
/// and the member reaches the shared native instance as a passwordless
/// superuser, so a name read as code would reach every other project's
/// data.
pub(super) fn mysql_script(
    copy: &DataCopy<'_>,
    phase: Phase,
    backup: Option<&str>,
) -> Result<Script> {
    let quoted = mysql_identifier(copy.member.database);
    let mut script = mysql_frame(copy)?;
    match phase {
        // A target with no database yet, a freshly installed native
        // instance, is saved as an empty one rather than refusing the
        // switch.
        Phase::Backup => {
            script.var(
                "ENSURE_SQL",
                format!("CREATE DATABASE IF NOT EXISTS {quoted};\n"),
            )?;
            script
                .line(BACKUP_CHANNEL)
                .line("wait_for target_ready")
                .line("printf '%s' \"$ENSURE_SQL\" | target_load")
                .line(BACKUP_TARGET);
        }
        Phase::Load => {
            script.var(
                "EMPTY_SQL",
                format!("DROP DATABASE IF EXISTS {quoted};\nCREATE DATABASE {quoted};\n"),
            )?;
            script
                .line("wait_for target_ready")
                .line("wait_for source_ready");
            if copy.direction == CopyDirection::ToNative
                && copy.member.username != NATIVE_ADMINISTRATOR
            {
                script
                    .var("LOGIN_SQL", mysql_login(copy))?
                    .line("printf '%s' \"$LOGIN_SQL\" | target_side \"$MYSQL\" --binary-mode");
            }
            script
                .line("printf '%s' \"$EMPTY_SQL\" | target_load")
                .line(LOAD_FROM_SOURCE);
        }
        Phase::Restore => {
            script.var("DROP_SQL", format!("DROP DATABASE IF EXISTS {quoted};\n"))?;
            backup_variable(&mut script, backup)?;
            script
                .line("wait_for target_ready")
                .line("printf '%s' \"$DROP_SQL\" | target_load")
                .line(RESTORE_BACKUP);
        }
    }
    Ok(script)
}

fn mysql_identifier(value: &str) -> String {
    format!("`{}`", value.replace('`', "``"))
}
