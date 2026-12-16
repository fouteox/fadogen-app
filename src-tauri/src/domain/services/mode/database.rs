//! Reconcile a project's database identity without replacing its volume.
//!
//! Image environment is bootstrap-only. A stable administrator, scoped to
//! the volume, creates application identities after an active start. A
//! separate receipt survives OFF deposits, failed SQL and application exits.

use std::io::Write;
use std::path::{Path, PathBuf};

use crate::domain::services::error::{Result, ServiceError};
use crate::domain::units::catalog::{DatabaseEngine, ProjectDatabase};
use crate::infra::podman::PodmanPort;
use crate::shared::shell::{Script, shell_quote};

use super::copy_due::CopyMember;
use super::member_wait::{self, Settled, Unsettled};
use super::projects::{self, ProjectPod};

/// The two roles the reconciliation reserves, which the data copy borrows:
/// the volume's bootstrap superuser, and the role every application login
/// starts its sessions as and every object of the project belongs to.
pub(super) const POSTGRES_ADMIN: &str = crate::domain::units::catalog::POSTGRESQL_ADMIN_ROLE;
pub(super) const POSTGRES_OWNER: &str = "_fadogen_owner";

fn state_path(
    reference_dir: &Path,
    slug: &str,
    volume_key: &str,
    engine: DatabaseEngine,
    major: &str,
    suffix: &str,
) -> PathBuf {
    let volume = crate::domain::units::catalog::member_volume_name(
        slug,
        volume_key,
        &format!(
            "{}{major}",
            crate::domain::units::catalog::database_engine_key(engine)
        ),
    );
    state_directory(reference_dir).join(format!("{volume}.{suffix}"))
}

fn state_directory(reference_dir: &Path) -> PathBuf {
    reference_dir.join(".database")
}

fn private_directory(path: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(path)?;
    #[cfg(unix)]
    if let Some(parent) = path.parent() {
        std::fs::File::open(parent)?.sync_all()?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// The credential survives engine switches and removal of the Unit family,
/// like the volume itself. Atomic publication prevents a partial credential
/// becoming the next bootstrap value after an interrupted host write.
/// The credential this member's volume was bootstrapped with, WITHOUT
/// creating one: `None` says no member of that engine and major ever ran
/// here. The readers that only address an existing server need this,
/// minting a fresh value would hand them a credential no server knows.
pub fn recorded_administrator_password(
    reference_dir: &Path,
    slug: &str,
    volume_key: &str,
    engine: DatabaseEngine,
    major: &str,
) -> Result<Option<String>> {
    let path = state_path(reference_dir, slug, volume_key, engine, major, "credential");
    match std::fs::read_to_string(&path) {
        Ok(value) if value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit()) => {
            Ok(Some(value))
        }
        Ok(_) => Err(ServiceError::InitFailed(
            "invalid database administrator credential".into(),
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

pub fn administrator_password(
    reference_dir: &Path,
    slug: &str,
    volume_key: &str,
    engine: DatabaseEngine,
    major: &str,
) -> Result<String> {
    let path = state_path(reference_dir, slug, volume_key, engine, major, "credential");
    match std::fs::read_to_string(&path) {
        Ok(value) if value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit()) => {
            // A concurrent publisher may not have synced the directory yet.
            #[cfg(unix)]
            std::fs::File::open(state_directory(reference_dir))?.sync_all()?;
            return Ok(value);
        }
        Ok(_) => {
            return Err(ServiceError::InitFailed(
                "invalid database administrator credential".into(),
            ));
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    let directory = &state_directory(reference_dir);
    private_directory(directory)?;
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    let value = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    file.write_all(value.as_bytes())?;
    file.as_file().sync_all()?;
    match file.persist_noclobber(&path) {
        Ok(_) => {
            #[cfg(unix)]
            std::fs::File::open(directory)?.sync_all()?;
            Ok(value)
        }
        Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => {
            administrator_password(reference_dir, slug, volume_key, engine, major)
        }
        Err(e) => Err(e.error.into()),
    }
}

pub fn validate(database: &ProjectDatabase) -> Result<()> {
    if [
        database.database.as_str(),
        database.username.as_str(),
        database.password.as_str(),
    ]
    .iter()
    .any(|value| value.contains('\0'))
        || database.username.chars().any(char::is_control)
        || database.database.chars().any(char::is_control)
        || database.username.is_empty()
        || database.database.is_empty()
        || (database.engine == DatabaseEngine::PostgreSql
            && [POSTGRES_ADMIN, POSTGRES_OWNER].contains(&database.username.as_str()))
    {
        return Err(ServiceError::InvalidInput(
            "invalid or reserved project database identity".into(),
        ));
    }
    Ok(())
}

fn desired(database: &ProjectDatabase) -> String {
    serde_json::json!([
        database.database,
        database.username,
        database.password,
        database.port
    ])
    .to_string()
}

/// A recreated Machine has new volumes despite retained host receipts.
/// Forget only runtime assertions, never the credentials used to bootstrap
/// those volumes again. This runs before depositing any new Units.
pub fn invalidate_receipts(reference_dir: &Path) -> Result<()> {
    let directory = reference_dir.join(".database");
    let entries = match std::fs::read_dir(&directory) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    for entry in entries {
        let path = entry?.path();
        if path
            .extension()
            .is_some_and(|extension| extension == "applied")
        {
            std::fs::remove_file(path)?;
        }
    }
    #[cfg(unix)]
    std::fs::File::open(directory)?.sync_all()?;
    Ok(())
}

/// The receipt participates in pod planning: after partial SQL, reverting
/// the .env to an older rendering must not mistake that rendering's marker
/// for proof of the database state.
pub fn needs_reconciliation(reference_dir: &Path, pod: &ProjectPod) -> bool {
    pod.database.as_ref().is_some_and(|database| {
        let receipt = state_path(
            reference_dir,
            &pod.slug,
            &pod.volume_key,
            database.engine,
            crate::domain::units::catalog::image_major(&database.image.tag),
            "applied",
        );
        std::fs::read_to_string(receipt).map_or(true, |value| value != desired(database))
    })
}

/// What the database half of the post-gesture boundary leaves to the rest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Identity {
    /// The member's identity is the one its receipt records, or the pod has
    /// no database member: the other members and the marker may follow.
    Reconciled,
    /// The member is stopped with pending SQL: the pod keeps its old marker,
    /// and the next active gesture finishes this work before recording it.
    Pending,
}

/// Completes the shared post-gesture boundary of switches and startup: the
/// database identity, then the other members and the marker. A gesture runs
/// the two halves itself, with the data copy between them, which needs the
/// identity and nothing of the other members (issue #496).
pub async fn finish(
    podman: &impl PodmanPort,
    reference_dir: &Path,
    pod: &ProjectPod,
) -> Result<()> {
    match reconcile_identity(podman, reference_dir, pod).await? {
        Identity::Reconciled => finish_members(podman, reference_dir, pod).await,
        Identity::Pending => Ok(()),
    }
}

/// The database half of [`finish`]: waits for the member and reconciles its
/// identity when its receipt is not current.
pub async fn reconcile_identity(
    podman: &impl PodmanPort,
    reference_dir: &Path,
    pod: &ProjectPod,
) -> Result<Identity> {
    if let Some(database) = &pod.database {
        let receipt = state_path(
            reference_dir,
            &pod.slug,
            &pod.volume_key,
            database.engine,
            crate::domain::units::catalog::image_major(&database.image.tag),
            "applied",
        );
        let expected = desired(database);
        let previous = match std::fs::read_to_string(&receipt) {
            Ok(value) => Some(value),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        if previous.as_deref() != Some(expected.as_str()) {
            // The gesture drives the pod's service alone and its members
            // start behind it: one still `activating` is waited for, within
            // the start timeout its own Unit writes (issue #203).
            let service = format!("fadogen-{}-db.service", pod.slug);
            let bound = pod.member_start_timeout(CopyMember::Database);
            match member_wait::settled(podman, &service, bound).await {
                Ok(Settled::Inactive) => return Ok(Identity::Pending),
                Ok(Settled::Failed) if !pod.enabled => return Ok(Identity::Pending),
                Ok(Settled::Failed) => {
                    return Err(failure(pod, "database member failed before reconciliation"));
                }
                Ok(Settled::Active) => {}
                Err(Unsettled::Unobserved) => {
                    return Err(failure(pod, "database activity could not be observed"));
                }
                Err(Unsettled::TimedOut(bound)) => {
                    return Err(failure(
                        pod,
                        &Unsettled::still_activating("database member", bound),
                    ));
                }
                Err(Unsettled::Indeterminate) => {
                    return Err(failure(pod, "database activity is indeterminate"));
                }
            }
            // Retire the old assertion before changing server state. A
            // failed probe may follow successful ALTERs; preserving the old
            // receipt would falsely accept a later .env rollback.
            if previous.is_some() {
                std::fs::remove_file(&receipt)?;
                #[cfg(unix)]
                std::fs::File::open(state_directory(reference_dir))?.sync_all()?;
            }
            reconcile(podman, &format!("fadogen-{}-db", pod.slug), database)
                .await
                .map_err(|phase| {
                    // The phase is one of a few fixed words and never the
                    // client's own output, which can echo whole queries.
                    log::warn!(
                        "[Mode] Identity reconciliation of {} stopped: {phase}",
                        pod.slug
                    );
                    failure(
                        pod,
                        "database identity reconciliation failed; retry the project gesture",
                    )
                })?;
            let directory = &state_directory(reference_dir);
            private_directory(directory)?;
            let mut file = tempfile::NamedTempFile::new_in(directory)?;
            file.write_all(expected.as_bytes())?;
            file.as_file().sync_all()?;
            file.persist(receipt).map_err(|e| e.error)?;
        }
    }
    Ok(Identity::Reconciled)
}

/// The rest of [`finish`], once the identity is reconciled. The Garage
/// member, where a pod carries one, is initialized before the marker: a pod
/// whose cluster could not be initialized is not applied, and the next
/// gesture or launch comes back to it (ADR 0025).
pub async fn finish_members(
    podman: &impl PodmanPort,
    reference_dir: &Path,
    pod: &ProjectPod,
) -> Result<()> {
    if super::garage_member::finish(podman, pod).await? == super::garage_member::Finished::Pending {
        return Ok(());
    }
    projects::mark_applied(reference_dir, pod)?;
    Ok(())
}

fn failure(pod: &ProjectPod, detail: &str) -> ServiceError {
    ServiceError::UnitFailed {
        name: pod.pod_service(),
        detail: detail.into(),
    }
}

/// SQL and credentials travel over stdin; neither transport errors nor SQL
/// stderr are reflected to logs, where client errors can echo whole queries.
pub(super) async fn reconcile(
    podman: &impl PodmanPort,
    container: &str,
    database: &ProjectDatabase,
) -> Result<()> {
    validate(database)?;
    let script = reconciliation_script(database)?;
    let output = podman
        .exec_script(&shell_quote(container), &script)
        .await
        .map_err(|_| ServiceError::InitFailed("database reconciliation transport failed".into()))?;
    if !output.success() {
        let phase = match output.code {
            Some(10) => "database readiness timed out",
            Some(20) => "database identity SQL failed",
            Some(30) => "database TCP authentication failed",
            Some(40) => "the database named no rules file of its own",
            _ => "database reconciliation failed",
        };
        return Err(ServiceError::InitFailed(phase.into()));
    }
    Ok(())
}

/// One value as SQL reads it, whatever quote it carries. Shared with the
/// data copy, which names the project's database to `format('%I', …)` the
/// same way rather than quoting an identifier by hand.
pub(super) fn literal(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

pub(super) fn mysql_identifier(value: &str) -> String {
    format!("`{}`", value.replace('`', "``"))
}

fn postgres_identifier(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
}

fn mysql_sql(database: &ProjectDatabase) -> String {
    let name = mysql_identifier(&database.database);
    let user = format!("{}@'127.0.0.1'", literal(&database.username));
    let password = literal(&database.password);
    format!(
        "SET SESSION sql_mode = 'NO_BACKSLASH_ESCAPES';\nCREATE DATABASE IF NOT EXISTS {name};\nCREATE USER IF NOT EXISTS {user} IDENTIFIED BY {password};\nALTER USER {user} IDENTIFIED BY {password};\nGRANT ALL PRIVILEGES ON {name}.* TO {user};\n"
    )
}

fn postgres_sql(database: &ProjectDatabase) -> String {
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
pub(super) enum MysqlClient {
    /// The shell every SQL payload is handed to.
    Shell,
    /// The dump the data copy reads one side with.
    Dump,
    /// The probe that answers on reachability alone.
    Admin,
}

impl MysqlClient {
    pub(super) fn binary(self, engine: DatabaseEngine) -> &'static str {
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
pub(super) fn application_client(database: &ProjectDatabase) -> Result<Script> {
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
pub(super) const WAIT_READY: &str =
    "i=0\nuntil ready; do i=$((i+1)); [ \"$i\" -lt 60 ] || exit 10; sleep 1; done";

/// `admin [option…]`, the volume's administrator: the socket's `root` of
/// the mysql family, whose password is `DB_ADMIN_PASSWORD`, or PostgreSQL's
/// bootstrap superuser, `PG_ADMIN`, over the socket that trusts it.
fn administrator(database: &ProjectDatabase) -> Result<Script> {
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

fn reconciliation_script(database: &ProjectDatabase) -> Result<Script> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::services::php::model::PhpConfig;
    use crate::domain::units::catalog;
    use crate::domain::units::model::test_tree;
    use crate::infra::podman::{
        CommandOutput,
        fake::{PodmanCall, ScriptedPodman},
    };

    fn pod(engine: DatabaseEngine) -> ProjectPod {
        ProjectPod {
            project_id: "ab123456".into(),
            slug: "app".into(),
            path: test_tree("/tmp/app"),
            mount: crate::domain::services::mode::projects::ProjectMount::resolve(
                crate::domain::services::mode::engine::Platform::current(),
                &test_tree("/tmp/app"),
                &test_tree("/tmp/app/public"),
            )
            .unwrap(),
            php_config: PhpConfig::default(),
            image: catalog::frankenphp_image("8.4").unwrap(),
            container_port: 18080,
            enabled: true,
            octane: false,
            replayed_off: false,
            volume_key: "ab123456".into(),
            database: Some(ProjectDatabase {
                engine,
                image: catalog::database_image(engine, catalog::highest_database_major(engine))
                    .unwrap(),
                port: 3306,
                database: "app".into(),
                username: "app".into(),
                password: "secret".into(),
                administrator_password: "admin-secret".into(),
                options: vec![],
                url_scheme: None,
            }),
            schema_connection: None,
            cache: None,
            typesense: false,
            typesense_member: None,
            s3_endpoint: None,
            garage_member: None,
            reverb: None,
        }
    }

    fn output(code: i32, stdout: &str) -> CommandOutput {
        CommandOutput {
            code: Some(code),
            stdout: stdout.into(),
            stderr: String::new(),
        }
    }

    #[test]
    fn reading_an_absent_credential_creates_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let recorded =
            recorded_administrator_password(dir.path(), "app", "a123", DatabaseEngine::MySql, "8")
                .unwrap();
        assert_eq!(recorded, None);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn damaged_credentials_are_never_replaced_or_returned() {
        let dir = tempfile::tempdir().unwrap();
        let engine = DatabaseEngine::MySql;
        let provision = || administrator_password(dir.path(), "app", "a123", engine, "8");
        let read = || recorded_administrator_password(dir.path(), "app", "a123", engine, "8");
        let published = provision().unwrap();
        assert_eq!(read().unwrap(), Some(published));
        let path = state_path(dir.path(), "app", "a123", engine, "8", "credential");
        for invalid in ["a".repeat(63), "g".repeat(64)] {
            std::fs::write(&path, &invalid).unwrap();
            assert!(matches!(read(), Err(ServiceError::InitFailed(_))));
            assert!(matches!(provision(), Err(ServiceError::InitFailed(_))));
            assert_eq!(std::fs::read_to_string(&path).unwrap(), invalid);
        }
    }
    #[test]
    fn administrator_survives_engine_switches_and_is_private() {
        let dir = tempfile::tempdir().unwrap();
        let a =
            administrator_password(dir.path(), "app", "a123", DatabaseEngine::MySql, "8").unwrap();
        let b = administrator_password(dir.path(), "app", "a123", DatabaseEngine::PostgreSql, "17")
            .unwrap();
        assert_ne!(a, b);
        assert_eq!(
            a,
            administrator_password(dir.path(), "app", "a123", DatabaseEngine::MySql, "8").unwrap()
        );
        // The credential is scoped to the volume, and the volume is keyed by
        // major too: another major is another data directory (ADR 0025).
        assert_ne!(
            a,
            administrator_password(dir.path(), "app", "a123", DatabaseEngine::MySql, "9").unwrap()
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let path = state_path(
                dir.path(),
                "app",
                "a123",
                DatabaseEngine::MySql,
                "8",
                "credential",
            );
            assert_eq!(
                std::fs::metadata(path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }

    #[tokio::test]
    async fn stopped_delta_survives_deposits_until_the_next_active_start() {
        let dir = tempfile::tempdir().unwrap();
        let mut pod = pod(DatabaseEngine::MySql);
        let running = ScriptedPodman::new()
            .ssh_output(output(0, "active\n"))
            .ssh_output(output(0, ""));
        finish(&running, dir.path(), &pod).await.unwrap();
        assert!(
            projects::pods_needing_reconciliation(std::slice::from_ref(&pod), dir.path())
                .is_empty()
        );
        pod.enabled = false;
        pod.database.as_mut().unwrap().password = "changed".into();
        for _ in 0..2 {
            let stopped = ScriptedPodman::new().ssh_output(output(3, "inactive\n"));
            finish(&stopped, dir.path(), &pod).await.unwrap();
            assert_eq!(stopped.calls().len(), 1, "no exec in an inactive member");
            assert_eq!(
                projects::pods_needing_reconciliation(std::slice::from_ref(&pod), dir.path()).len(),
                1
            );
        }
        pod.enabled = true;
        let running = ScriptedPodman::new()
            .ssh_output(output(0, "active\n"))
            .ssh_output(output(0, ""));
        finish(&running, dir.path(), &pod).await.unwrap();
        assert!(
            projects::pods_needing_reconciliation(std::slice::from_ref(&pod), dir.path())
                .is_empty()
        );
        let unchanged = ScriptedPodman::new();
        finish(&unchanged, dir.path(), &pod).await.unwrap();
        assert!(
            unchanged.calls().is_empty(),
            "no SQL without an identity delta"
        );
    }

    #[tokio::test]
    async fn a_new_slug_has_a_new_volume_and_cannot_inherit_a_receipt() {
        let dir = tempfile::tempdir().unwrap();
        let mut pod = pod(DatabaseEngine::MySql);
        let original = administrator_password(
            dir.path(),
            &pod.slug,
            &pod.volume_key,
            DatabaseEngine::MySql,
            "8",
        )
        .unwrap();
        let running = ScriptedPodman::new()
            .ssh_output(output(0, "active\n"))
            .ssh_output(output(0, ""));
        finish(&running, dir.path(), &pod).await.unwrap();
        pod.slug = "renamed".into();
        let new = administrator_password(
            dir.path(),
            &pod.slug,
            &pod.volume_key,
            DatabaseEngine::MySql,
            "8",
        )
        .unwrap();
        assert_ne!(original, new);
        assert!(needs_reconciliation(dir.path(), &pod));
        let running = ScriptedPodman::new()
            .ssh_output(output(0, "active\n"))
            .ssh_output(output(0, ""));
        finish(&running, dir.path(), &pod).await.unwrap();
        assert_eq!(running.calls().len(), 2);
    }

    #[tokio::test]
    async fn recreated_machine_forgets_receipts_but_retains_bootstrap_credentials() {
        let dir = tempfile::tempdir().unwrap();
        let pod = pod(DatabaseEngine::MySql);
        let password = administrator_password(
            dir.path(),
            &pod.slug,
            &pod.volume_key,
            DatabaseEngine::MySql,
            "8",
        )
        .unwrap();
        let initial = ScriptedPodman::new()
            .ssh_output(output(0, "active\n"))
            .ssh_output(output(0, ""));
        finish(&initial, dir.path(), &pod).await.unwrap();
        invalidate_receipts(dir.path()).unwrap();
        assert_eq!(
            password,
            administrator_password(
                dir.path(),
                &pod.slug,
                &pod.volume_key,
                DatabaseEngine::MySql,
                "8"
            )
            .unwrap()
        );
        assert!(needs_reconciliation(dir.path(), &pod));
        let recreated = ScriptedPodman::new()
            .ssh_output(output(0, "active\n"))
            .ssh_output(output(0, ""));
        finish(&recreated, dir.path(), &pod).await.unwrap();
        assert_eq!(recreated.calls().len(), 2);
        assert!(!needs_reconciliation(dir.path(), &pod));
    }

    #[tokio::test]
    async fn reverting_env_after_partial_sql_failure_still_reconciles() {
        let dir = tempfile::tempdir().unwrap();
        let mut pod = pod(DatabaseEngine::MySql);
        let initial = ScriptedPodman::new()
            .ssh_output(output(0, "active\n"))
            .ssh_output(output(0, ""));
        finish(&initial, dir.path(), &pod).await.unwrap();
        pod.database.as_mut().unwrap().password = "replacement".into();
        let partial = ScriptedPodman::new()
            .ssh_output(output(0, "active\n"))
            .ssh_output(output(1, ""));
        assert!(finish(&partial, dir.path(), &pod).await.is_err());
        pod.database.as_mut().unwrap().password = "secret".into();
        assert_eq!(
            projects::pods_needing_reconciliation(std::slice::from_ref(&pod), dir.path()).len(),
            1,
            "the server may already use the failed replacement, despite the restored .env"
        );
        let restored = ScriptedPodman::new()
            .ssh_output(output(0, "active\n"))
            .ssh_output(output(0, ""));
        finish(&restored, dir.path(), &pod).await.unwrap();
        assert_eq!(restored.calls().len(), 2);
    }

    #[tokio::test]
    async fn failure_retains_pending_work_and_never_exposes_sql_or_credentials() {
        for engine in [
            DatabaseEngine::MariaDb,
            DatabaseEngine::MySql,
            DatabaseEngine::PostgreSql,
        ] {
            let dir = tempfile::tempdir().unwrap();
            let pod = pod(engine);
            let mut failed = output(1, "");
            failed.stderr = "secret SQL admin-secret".into();
            let fake = ScriptedPodman::new()
                .ssh_output(output(0, "active\n"))
                .ssh_output(failed);
            let error = finish(&fake, dir.path(), &pod).await.unwrap_err();
            assert!(
                matches!(&error, ServiceError::UnitFailed { name, .. } if name == &pod.pod_service())
            );
            assert!(!error.to_string().contains("secret"));
            assert!(!projects::has_applied_marker(dir.path(), &pod.slug).unwrap());
            let calls = fake.calls();
            let PodmanCall::Ssh { command, stdin } = &calls[1] else {
                panic!("exec expected")
            };
            assert_eq!(
                command,
                &["podman", "exec", "-i", "'fadogen-app-db'", "sh", "-s"]
            );
            assert!(!command.join(" ").contains("secret"));
            assert!(stdin.is_some());
        }
    }

    #[tokio::test]
    async fn a_failed_enabled_database_is_not_reported_as_applied() {
        let dir = tempfile::tempdir().unwrap();
        let pod = pod(DatabaseEngine::MySql);
        let failed = ScriptedPodman::new().ssh_output(output(3, "failed\n"));
        let error = finish(&failed, dir.path(), &pod).await.unwrap_err();
        assert!(
            matches!(error, ServiceError::UnitFailed { name, .. } if name == pod.pod_service())
        );
        assert_eq!(failed.calls().len(), 1, "never exec in a failed member");
        assert!(!projects::has_applied_marker(dir.path(), &pod.slug).unwrap());
    }

    #[tokio::test(start_paused = true)]
    async fn an_activating_member_is_waited_for_and_then_reconciled() {
        // On a local host the member is still `activating` when the gesture
        // reads it, no Machine round trip covering the window (issue #203).
        let dir = tempfile::tempdir().unwrap();
        let pod = pod(DatabaseEngine::MariaDb);
        let podman = ScriptedPodman::new()
            .ssh_output(output(3, "activating\n"))
            .ssh_output(output(0, "active\n"))
            .ssh_output(output(0, ""));
        finish(&podman, dir.path(), &pod).await.unwrap();
        assert_eq!(podman.calls().len(), 3, "two reads, then the identity SQL");
        assert!(projects::has_applied_marker(dir.path(), &pod.slug).unwrap());
        assert!(!needs_reconciliation(dir.path(), &pod));
    }

    #[tokio::test(start_paused = true)]
    async fn a_member_activating_past_its_start_timeout_names_the_wait() {
        let dir = tempfile::tempdir().unwrap();
        let pod = pod(DatabaseEngine::MariaDb);
        let bound = pod.member_start_timeout(CopyMember::Database);
        assert_eq!(
            bound.as_secs(),
            90,
            "the bound is the member's TimeoutStartSec"
        );
        let mut podman = ScriptedPodman::new();
        // One read every quarter of a second, and the one at the bound.
        for _ in 0..=bound.as_secs() * 4 {
            podman = podman.ssh_output(output(3, "activating\n"));
        }
        let before = tokio::time::Instant::now();
        let error = finish(&podman, dir.path(), &pod).await.unwrap_err();
        assert_eq!(before.elapsed(), bound);
        let ServiceError::UnitFailed { detail, .. } = error else {
            panic!("{error}");
        };
        assert_eq!(detail, "database member was still activating after 90 s");
        assert!(!projects::has_applied_marker(dir.path(), &pod.slug).unwrap());
    }

    #[tokio::test(start_paused = true)]
    async fn a_member_that_fails_while_activating_keeps_its_own_failure() {
        let dir = tempfile::tempdir().unwrap();
        let pod = pod(DatabaseEngine::MariaDb);
        let podman = ScriptedPodman::new()
            .ssh_output(output(3, "activating\n"))
            .ssh_output(output(3, "failed\n"));
        let error = finish(&podman, dir.path(), &pod).await.unwrap_err();
        let ServiceError::UnitFailed { detail, .. } = error else {
            panic!("{error}");
        };
        assert_eq!(detail, "database member failed before reconciliation");
        assert_eq!(podman.calls().len(), 2, "never exec in a failed member");
    }

    #[test]
    fn control_characters_in_names_are_rejected_before_sql() {
        let mut database = pod(DatabaseEngine::PostgreSql).database.unwrap();
        for name in ["line\nfeed", "carriage\rreturn", "a\tname", "nul\0byte"] {
            database.username = name.into();
            assert!(validate(&database).is_err());
        }
        database.username = "slash\\and\"quote".into();
        database.password = "a\nmultiline password".into();
        assert!(validate(&database).is_ok());
    }

    #[test]
    fn readiness_uses_the_client_binary_provided_by_each_image() {
        for (engine, executable) in [
            (DatabaseEngine::MariaDb, "mariadb-admin"),
            (DatabaseEngine::MySql, "mysqladmin"),
            (DatabaseEngine::PostgreSql, "pg_isready"),
        ] {
            let db = pod(engine).database.unwrap();
            let script = String::from_utf8(reconciliation_script(&db).unwrap().render()).unwrap();
            let ready = script
                .lines()
                .find(|line| line.starts_with("ready() { "))
                .unwrap();
            assert!(
                ready.contains(executable)
                    || script.contains(&format!("MYSQLADMIN='{executable}'")),
                "{engine:?}: {script}"
            );
        }
    }

    #[test]
    fn the_hba_rules_are_written_where_the_server_says_they_live() {
        // PGDATA is not the mount point: the postgres 18 image mounts
        // /var/lib/postgresql and keeps its data under
        // /var/lib/postgresql/18/docker, where 14 to 17 mount the data
        // directory itself. A path spelled out here writes the rules where
        // no server reads them, and the reconciliation dies on the move.
        let script = String::from_utf8(
            reconciliation_script(&pod(DatabaseEngine::PostgreSql).database.unwrap())
                .unwrap()
                .render(),
        )
        .unwrap();
        assert!(script.contains("SHOW hba_file;"));
        assert!(
            !script.contains("/var/lib/postgresql"),
            "the server names its own file: {script}"
        );
    }

    #[test]
    fn postgres_database_names_are_not_connection_strings() {
        let mut database = pod(DatabaseEngine::PostgreSql).database.unwrap();
        database.database = "host=127.0.0.1 port=1".into();
        let script = String::from_utf8(reconciliation_script(&database).unwrap().render()).unwrap();
        assert!(script.contains("DB_DATABASE='host=127.0.0.1 port=1'\n"));
        assert!(script.contains("PGDATABASE=$DB_DATABASE psql"));
        assert!(!script.contains("-d \"$DB_DATABASE\""));
    }

    #[test]
    fn sql_handles_identifiers_and_values_without_destructive_statements() {
        let mut db = pod(DatabaseEngine::MySql).database.unwrap();
        db.database = "a`b\"c".into();
        db.username = "o'reilly".into();
        db.password = "p'\\$()`\nEOF".into();
        let mysql = mysql_sql(&db);
        assert!(mysql.contains("`a``b\"c`"));
        assert!(mysql.contains("'o''reilly'@'127.0.0.1'"));
        assert!(mysql.contains("NO_BACKSLASH_ESCAPES"));
        let postgres = postgres_sql(&db);
        assert!(postgres.contains("ALTER ROLE \"o'reilly\""));
        assert!(postgres.contains("SET role = '_fadogen_owner'"));
        for sql in [mysql, postgres] {
            assert!(!sql.contains("DROP "));
        }
    }
}

#[cfg(test)]
mod image_tests {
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
            administrator_password: administrator_password(
                dir,
                "qualification",
                "test",
                engine,
                major,
            )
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
            php_image: catalog::frankenphp_image("8.4").unwrap(),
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

    /// The schema `schema:dump` writes for `db`, by Laravel 12.58's own
    /// commands (`PostgresSchemaState`, `MySqlSchemaState`,
    /// `MariaDbSchemaState`), run as the administrator the way a native
    /// project's `root` login runs them.
    fn schema_dump_script(db: &ProjectDatabase) -> Script {
        let mut script = Script::new();
        script
            .var("DB_PORT", db.port.to_string())
            .unwrap()
            .var("DB_DATABASE", &db.database)
            .unwrap()
            .line("set -eu");
        match db.engine {
            DatabaseEngine::PostgreSql => {
                script.var("PG_ADMIN", POSTGRES_ADMIN).unwrap();
                script.line(
                    "dump() { pg_dump --no-owner --no-acl --port=\"$DB_PORT\" \
                     --username=\"$PG_ADMIN\" --dbname=\"$DB_DATABASE\" \"$@\"; }
dump --schema-only
dump -t migrations --data-only",
                );
            }
            DatabaseEngine::MySql | DatabaseEngine::MariaDb => {
                script
                    .var("DB_ADMIN_PASSWORD", &db.administrator_password)
                    .unwrap()
                    .var("MYSQLDUMP", MysqlClient::Dump.binary(db.engine))
                    .unwrap()
                    .line(
                        "dump() { MYSQL_PWD=$DB_ADMIN_PASSWORD \"$MYSQLDUMP\" --protocol=socket \
                         --user=root --no-tablespaces --skip-add-locks --skip-comments \
                         --skip-set-charset --tz-utc \"$@\"; }",
                    );
                if db.engine == DatabaseEngine::MySql {
                    script.line(
                        "base() { dump --column-statistics=0 --set-gtid-purged=OFF \"$DB_DATABASE\" \"$@\"; }",
                    );
                } else {
                    script.line("base() { dump \"$DB_DATABASE\" \"$@\"; }");
                }
                // `removeAutoIncrementingState` is a regex over the file.
                script.line(
                    "base --routines --no-data | sed -E 's/ AUTO_INCREMENT=[0-9]+//'
base migrations --no-create-info --skip-extended-insert --skip-routines --compact \
                     --complete-insert",
                );
            }
        }
        script
    }

    /// A schema as a Laravel project migrates it: its `migrations` rows, a
    /// table with an identity column and a unique index, and a view.
    fn laravel_schema(engine: DatabaseEngine) -> &'static str {
        if engine == DatabaseEngine::PostgreSql {
            "CREATE TABLE migrations (id SERIAL PRIMARY KEY, migration VARCHAR(255) NOT NULL, \
             batch INTEGER NOT NULL); INSERT INTO migrations (migration, batch) VALUES \
             ('0001_01_01_000000_create_users_table', 1), ('2026_09_01_000000_create_posts', 1); \
             CREATE TABLE users (id BIGSERIAL PRIMARY KEY, email VARCHAR(255) NOT NULL UNIQUE); \
             CREATE VIEW user_emails AS SELECT email FROM users;"
        } else {
            "CREATE TABLE migrations (id INT UNSIGNED AUTO_INCREMENT PRIMARY KEY, migration \
             VARCHAR(255) NOT NULL, batch INT NOT NULL); INSERT INTO migrations (migration, batch) \
             VALUES ('0001_01_01_000000_create_users_table', 1), \
             ('2026_09_01_000000_create_posts', 1); CREATE TABLE users (id BIGINT UNSIGNED \
             AUTO_INCREMENT PRIMARY KEY, email VARCHAR(255) NOT NULL UNIQUE); \
             CREATE VIEW user_emails AS SELECT email FROM users;"
        }
    }

    /// Run only on an ephemeral CI host. A real `schema:dump` goes into an
    /// empty database under the project's login, is never loaded twice, and
    /// leaves a database the `.env` login writes to (issue #153).
    #[tokio::test]
    #[ignore = "requires an explicitly isolated Podman host; CI runs it"]
    async fn pinned_images_load_a_laravel_schema_dump_as_the_project() {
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
            let mut source = disposable_identity(dir.path(), engine);
            source.database = "migrated".into();
            source.username = "app".into();
            source.password = "app-secret".into();
            let container = start_member(&source).await;
            reconcile(&container, "unused", &source)
                .await
                .unwrap_or_else(|e| panic!("{engine:?}: {e}"));
            let migrated = app_query(&container, &source, laravel_schema(engine)).await;
            assert!(migrated.success(), "{engine:?}: {}", migrated.stderr);
            let dumped = run_script(&container, &schema_dump_script(&source)).await;
            assert!(dumped.success(), "{engine:?} dump: {}", dumped.stderr);
            let dump = dumped.stdout;
            assert!(dump.contains("migrations"), "{engine:?}: {dump}");

            // The database the pod gets on a fresh clone: reconciled, empty.
            let mut fresh = source.clone();
            fresh.database = "fresh".into();
            reconcile(&container, "unused", &fresh).await.unwrap();
            let loaded = run_script(
                &container,
                &super::super::schema_dump::load_script(&fresh, dump.as_bytes()).unwrap(),
            )
            .await;
            assert!(loaded.success(), "{engine:?} load: {}", loaded.stderr);
            assert_eq!(loaded.stdout.trim(), "loaded", "{engine:?}");

            // What `migrate` finds: the rows of its table, so it runs only
            // what came after the dump, and tables the login writes to.
            let written = app_query(
                &container,
                &fresh,
                "INSERT INTO users (email) VALUES ('a@example.test'); ALTER TABLE users ADD \
                 COLUMN name VARCHAR(255); SELECT COUNT(*) FROM migrations;",
            )
            .await;
            assert!(written.success(), "{engine:?} write: {}", written.stderr);
            // psql tags each statement before the count's own line.
            assert_eq!(
                written.stdout.trim().lines().last(),
                Some("2"),
                "{engine:?}"
            );
            if engine == DatabaseEngine::PostgreSql {
                let owner = app_query(
                    &container,
                    &fresh,
                    "SELECT tableowner FROM pg_tables WHERE tablename = 'users';",
                )
                .await;
                assert_eq!(owner.stdout.trim(), POSTGRES_OWNER);
            }

            // A database that has a table is never loaded again.
            let again = run_script(
                &container,
                &super::super::schema_dump::load_script(&fresh, dump.as_bytes()).unwrap(),
            )
            .await;
            assert!(again.success(), "{engine:?}: {}", again.stderr);
            assert_eq!(again.stdout.trim(), "kept", "{engine:?}");
            let kept = app_query(&container, &fresh, "SELECT COUNT(*) FROM users;").await;
            assert_eq!(kept.stdout.trim(), "1", "{engine:?}: the row survives");

            // A dump that breaks halfway leaves no table behind, so the next
            // pass loads it again.
            let mut broken = source.clone();
            broken.database = "broken".into();
            reconcile(&container, "unused", &broken).await.unwrap();
            let failed = run_script(
                &container,
                &super::super::schema_dump::load_script(
                    &broken,
                    b"CREATE TABLE first (id INTEGER);\nTHIS IS NOT SQL;\n",
                )
                .unwrap(),
            )
            .await;
            assert_eq!(failed.code, Some(30), "{engine:?}: {}", failed.stdout);
            assert!(failed.stdout.trim().is_empty(), "{engine:?}");
            let count = if engine == DatabaseEngine::PostgreSql {
                "SELECT count(*) FROM pg_tables WHERE schemaname = 'public';"
            } else {
                "SELECT COUNT(*) FROM information_schema.tables WHERE table_schema = DATABASE();"
            };
            let left = app_query(&container, &broken, count).await;
            assert_eq!(left.stdout.trim(), "0", "{engine:?}: {}", left.stderr);
        }
    }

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
}
