use super::*;

/// Where a PostgreSQL client finds each side, and as whom,
/// `<side>_side <program> [option…]`, and how each side is probed.
///
/// The member answers on the container's own socket, where the `local all
/// all trust` rule its HBA file opens with lets the volume's bootstrap
/// superuser, `PG_ADMIN`, in whatever user `podman exec` lands on. The
/// native instance is joined through the host gateway on the very port the
/// project's `.env` names, gvproxy makes that connection arrive on the
/// host's own loopback, which `initdb --auth-host=trust` trusts, as the
/// passwordless superuser Fadogen's installation leaves. Neither side asks
/// for a password, so none travels.
///
/// The probes go over TCP on both sides, never the socket: the socket
/// already answers while the image runs the temporary bootstrap server of
/// a fresh volume, which serves no network, and a copy must never act on
/// that unfinished cluster, the identity reconciliation waits the same way
/// for the same reason. `pg_isready` answers on reachability alone, so it
/// carries no credential; it is pointed at the maintenance database
/// because a probe without one has the server look for a database named
/// after the user it fell back to.
const POSTGRES_SIDES: &str = "member_side() { \"$@\" -p \"$DB_PORT\" -U \"$PG_ADMIN\"; }
native_side() { \"$@\" -h \"$GATEWAY\" -p \"$DB_PORT\" -U \"$NATIVE_ADMIN\"; }
member_ready() { pg_isready -q -d postgres -h 127.0.0.1 -p \"$DB_PORT\"; }
native_ready() { pg_isready -q -d postgres -h \"$GATEWAY\" -p \"$DB_PORT\"; }";

/// The clients of a PostgreSQL copy, over [`POSTGRES_SIDES`].
///
/// `target_admin` is the administrative client of the target, on the
/// maintenance database every cluster has: PostgreSQL refuses to drop the
/// database its own session is connected to.
///
/// `target_load` reloads the target, in the project's own database and
/// under the role that side gives its objects to, `TARGET_ROLE`.
/// `ON_ERROR_STOP` is to psql what the receipt file is to the pipe: without
/// it a dump that breaks loads halfway and psql still exits zero. The load
/// is one transaction, so a target it cannot fill stays empty rather than
/// half full. The session role costs the member's load its superuser: a
/// dump creating an extension only a superuser can create,
/// `pg_stat_statements` and the rest of contrib's untrusted ones, would fail
/// here where the way back to a project that names the native superuser
/// passes (#169). The probe
/// the copy runs first names those and refuses the copy before the target is
/// touched (issue #309). An extension the pinned image does not ship at all,
/// PostGIS for one, is a different refusal, and no role would lift it
/// (ADR 0015).
///
/// `<side>_dump` reads one side in plain SQL: the only form the backup's own
/// channel carries, and the one both phases load the same way. The owner
/// and the grants are left out because the two sides share no role, and
/// the load hands every object it creates to the target's own role instead.
const POSTGRES_CLIENTS: &str = "target_admin() { target_side env PGOPTIONS='-c search_path=pg_catalog' psql -X --no-password -v ON_ERROR_STOP=1 -d postgres; }
target_load() { target_side env PGOPTIONS=\"-c role=$TARGET_ROLE\" PGDATABASE=\"$DB_DATABASE\" psql -X --no-password -v ON_ERROR_STOP=1 --single-transaction; }
target_dump() { target_side env PGDATABASE=\"$DB_DATABASE\" pg_dump --no-password --no-owner --no-privileges; }
source_dump() { source_side env PGDATABASE=\"$DB_DATABASE\" pg_dump --no-password --no-owner --no-privileges; }";

/// The role one phase leaves the objects of the target to. In the pod that
/// is the role every application login starts its sessions as, so the
/// project's own login can migrate what the copy brought in. Natively it is
/// that login itself, the superuser or not (issue #762). Neither side knows
/// the other's roles, which is why the dump carries no owner at all.
///
/// The backup phase only creates a database that is missing, before that
/// login is known to the instance, so it hands it to the superuser.
fn postgres_owner<'a>(copy: &DataCopy<'a>, phase: Phase) -> &'a str {
    match (copy.direction, phase) {
        (CopyDirection::ToContainer, _) => database::POSTGRES_OWNER,
        (CopyDirection::ToNative, Phase::Load | Phase::Restore) => copy.member.username,
        (CopyDirection::ToNative, Phase::Backup) => NATIVE_ADMINISTRATOR,
    }
}

/// A role as `PGOPTIONS` carries it: the server splits that variable on
/// blanks and reads a backslash as an escape.
fn postgres_option(role: &str) -> String {
    role.chars()
        .flat_map(|c| {
            (c == '\\' || c.is_ascii_whitespace())
                .then_some('\\')
                .into_iter()
                .chain([c])
        })
        .collect()
}

/// The variables and functions every PostgreSQL script of a copy starts
/// with. `owner` is the role the target is loaded under.
fn postgres_frame(copy: &DataCopy<'_>, owner: &str) -> Result<Script> {
    let mut script = copy_variables(copy)?;
    script
        .var("PG_ADMIN", database::POSTGRES_ADMIN)?
        .var("TARGET_ROLE", postgres_option(owner))?
        .line("set -eu")
        .line(WAIT_FOR)
        .line(POSTGRES_SIDES)
        .line(sides(copy.direction))
        .line(POSTGRES_CLIENTS);
    Ok(script)
}

/// Administrative payloads pin their search path and their string literals,
/// as the identity reconciliation does: nothing loaded in a project's
/// database may shadow `format`, and the database name reaches the server as
/// a literal that `%I` turns into an identifier, never as one this app
/// quoted by hand.
pub(super) const POSTGRES_SQL_PREAMBLE: &str =
    "SET search_path = pg_catalog;\nSET standard_conforming_strings = on;\n";

/// The payload that leaves one side holding an empty database of that name,
/// owned by `owner`. `FORCE` is what makes it land on a database the
/// project's application still holds a connection to; it has been in
/// PostgreSQL since 13, below every major this catalog pins.
fn postgres_empty(database: &str, owner: &str) -> String {
    format!(
        "{POSTGRES_SQL_PREAMBLE}SELECT format('DROP DATABASE IF EXISTS %I WITH (FORCE)', \
         {name})\\gexec\nSELECT format('CREATE DATABASE %I OWNER %I', {name}, {owner})\\gexec\n",
        name = database::literal(database),
        owner = database::literal(owner)
    )
}

/// The same database, created only when it is missing: a target that has
/// none yet, a freshly installed native instance, is saved as an empty
/// one rather than refusing the switch.
fn postgres_ensure(database: &str, owner: &str) -> String {
    format!(
        "{POSTGRES_SQL_PREAMBLE}SELECT format('CREATE DATABASE %I OWNER %I', {name}, {owner}) WHERE \
         NOT EXISTS (SELECT FROM pg_database WHERE datname = {name})\\gexec\n",
        name = database::literal(database),
        owner = database::literal(owner)
    )
}

/// The login the project names, created on the native instance when it has
/// none by that name. It takes no password: the instance trusts its loopback,
/// and one that is already there is left as it is.
fn postgres_login(username: &str) -> String {
    format!(
        "{POSTGRES_SQL_PREAMBLE}SELECT format('CREATE ROLE %I LOGIN', {name}) WHERE NOT EXISTS \
         (SELECT FROM pg_roles WHERE rolname = {name})\\gexec\n",
        name = database::literal(username)
    )
}

pub(super) fn postgres_script(
    copy: &DataCopy<'_>,
    phase: Phase,
    backup: Option<&str>,
) -> Result<Script> {
    let database = copy.member.database;
    let owner = postgres_owner(copy, phase);
    let mut script = postgres_frame(copy, owner)?;
    match phase {
        Phase::Backup => {
            script.var("ENSURE_SQL", postgres_ensure(database, owner))?;
            script
                .line(BACKUP_CHANNEL)
                .line("wait_for target_ready")
                .line("printf '%s' \"$ENSURE_SQL\" | target_admin")
                .line(BACKUP_TARGET);
        }
        Phase::Load => {
            script.var("EMPTY_SQL", postgres_empty(database, owner))?;
            script
                .line("wait_for target_ready")
                .line("wait_for source_ready");
            if copy.direction == CopyDirection::ToNative {
                script
                    .var("LOGIN_SQL", postgres_login(owner))?
                    .line("printf '%s' \"$LOGIN_SQL\" | target_admin");
            }
            script
                .line("printf '%s' \"$EMPTY_SQL\" | target_admin")
                .line(LOAD_FROM_SOURCE);
        }
        // A plain dump names no database of its own, so the target is built
        // again before the backup goes back in. It is the last copy of what
        // the target held: what the project's own login cannot load, an
        // extension only a superuser creates or a login the instance does
        // not know, goes back in under the native superuser.
        Phase::Restore => {
            script.var("EMPTY_SQL", postgres_empty(database, owner))?;
            backup_variable(&mut script, backup)?;
            script
                .line("wait_for target_ready")
                .line("restore() {\n  printf '%s' \"$EMPTY_SQL\" | target_admin || return 1")
                .line(RESTORE_BACKUP)
                .line("}");
            if copy.direction == CopyDirection::ToNative && owner != NATIVE_ADMINISTRATOR {
                script
                    .var(
                        "ADMIN_EMPTY_SQL",
                        postgres_empty(database, NATIVE_ADMINISTRATOR),
                    )?
                    .line(
                        "restore || { EMPTY_SQL=$ADMIN_EMPTY_SQL; TARGET_ROLE=$NATIVE_ADMIN; restore; }",
                    );
            } else {
                script.line("restore");
            }
        }
    }
    Ok(script)
}

/// The extensions of the source the load cannot bring in under the owner
/// role (#169). An extension marked `superuser = false` needs no superuser,
/// trusted or not, so both columns are read; they exist since PostgreSQL 13,
/// below every major this catalog pins. An installed extension whose control
/// files are gone has no metadata to say it is safe, so it is kept too.
///
/// One row is one line: a name that is shaped like an extension name, or `?`
/// for one that is not, a quoted name holding a dot, a blank or a line
/// break, or for one with no metadata. No row ever prints a blank line, so
/// an empty output means no row at all.
const POSTGRES_SUPERUSER_EXTENSIONS: &str = "SELECT CASE WHEN v.name IS NOT NULL AND e.extname \
     ~ '^[A-Za-z0-9_-]+$' THEN e.extname ELSE '?' END FROM pg_extension e LEFT JOIN \
     pg_available_extension_versions v ON v.name = e.extname AND v.version = e.extversion WHERE \
     v.name IS NULL OR (v.superuser AND NOT v.trusted) ORDER BY 1;\n";

/// The probe a copy into the container runs before it saves the target. The
/// source first says whether it holds the project's database, from the
/// maintenance one. It then names the extensions the load would be refused,
/// and a copy that could not land is refused while the target is still
/// intact (issue #309).
/// It reads the source's catalog in the project's own database, where its
/// extensions live; `-q` keeps the preamble's command tags off standard
/// output, `-At` leaves one bare name per line.
pub(super) fn postgres_extensions_probe(copy: &DataCopy<'_>) -> Result<Script> {
    let mut script = postgres_frame(copy, database::POSTGRES_OWNER)?;
    script
        .var(
            "EXTENSIONS_SQL",
            format!("{POSTGRES_SQL_PREAMBLE}{POSTGRES_SUPERUSER_EXTENSIONS}"),
        )?
        .var(
            "HOLDS_SQL",
            format!(
                "{POSTGRES_SQL_PREAMBLE}SELECT 1 FROM pg_database WHERE datname = {};\n",
                database::literal(copy.member.database)
            ),
        )?
        .line(
            "source_holds() { printf '%s' \"$HOLDS_SQL\" | source_side psql -X --no-password -q -At -v ON_ERROR_STOP=1 -d postgres; }",
        )
        .line(
            "source_catalog() { source_side env PGDATABASE=\"$DB_DATABASE\" psql -X --no-password -q -At -v ON_ERROR_STOP=1; }",
        )
        .line("wait_for source_ready")
        .line(SOURCE_PRESENCE);
    if copy.spares_a_filled_target {
        script
            .var(
                "TABLES_SQL",
                format!("{POSTGRES_SQL_PREAMBLE}{}", database::POSTGRES_TABLES_COUNT),
            )?
            .line(
                "target_tables() { printf '%s' \"$TABLES_SQL\" | target_side env PGDATABASE=\"$DB_DATABASE\" psql -X --no-password -q -At -v ON_ERROR_STOP=1; }",
            )
            .line(TARGET_EMPTINESS);
    }
    script.line("printf '%s' \"$EXTENSIONS_SQL\" | source_catalog");
    Ok(script)
}

/// The names the probe printed, `None` when a line is not shaped like an
/// extension name. Each line is a catalog name and carries nothing of the
/// project, but only one of that shape is ever shown, so nothing else a
/// client could print reaches an error. Any other line, the query's `?` or
/// a blank one it never prints for a row, is still an extension the load
/// would be refused, so it is never read as no extension at all.
pub(super) fn superuser_extensions(printed: &str) -> Option<Vec<String>> {
    printed
        .lines()
        .map(|line| {
            (!line.is_empty()
                && line
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'))
            .then(|| line.to_string())
        })
        .collect()
}
