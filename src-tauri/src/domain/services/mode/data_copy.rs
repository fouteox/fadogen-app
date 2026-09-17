//! The logical copy of a project's data at its mode switch (ADR 0025).
//!
//! Each mode keeps its own storage — the shared native instances on one
//! side, the pod's volumes on the other — and a switch carries the
//! project's data across by dumping and reloading, never by sharing a
//! directory nor by copying files. The dump absorbs the version gap the
//! pinned images leave (ADR 0015), which is its whole reason to exist.
//!
//! Every client runs inside the member container, which has them all, and
//! reaches the other side through the host gateway: the bench measured
//! 1 490 MB/s that way against 170 through the `podman exec` channel. The
//! host only ever carries the backup.
//!
//! The order never changes: the target is dumped under the app's data
//! directory, emptied, then reloaded from the source; the source is only
//! ever read. A copy that fails reloads the target from that backup.

use std::path::{Path, PathBuf};

use sqlx::SqlitePool;

use crate::domain::servers::provisioning::shell_quote;
use crate::domain::services::datastore::model::ServiceVersion;
use crate::domain::services::datastore::repository as datastore_repo;
use crate::domain::services::error::{Result, ServiceError};
use crate::domain::services::mode::database;
use crate::domain::services::mode::engine::Platform;
use crate::domain::services::mode::manager::ModeHandles;
use crate::domain::services::mode::model::UnitPaths;
use crate::domain::services::mode::native_link;
use crate::domain::services::mode::projects::{self, ProjectNativeInputs, ProjectPod};
use crate::domain::units::catalog::{self, DatabaseEngine};
use crate::infra::podman::PodmanPort;
use crate::shared::constants::events;
use crate::shared::event_emitter::EventEmitter;
use crate::shared::events as typed_events;

/// The login Fadogen's native database instances answer on: every engine
/// is initialized with a passwordless superuser, which is what a project's
/// `.env` is given at creation
/// ([`ServiceType::default_credentials`](crate::domain::services::datastore::model::ServiceType::default_credentials)).
const NATIVE_ADMINISTRATOR: &str = "root";

/// Which way a project's data travels at its switch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyDirection {
    /// Into the pod: the native instance is read, the member is reloaded.
    ToContainer,
    /// Back out of the pod: the member is read, the native instance is
    /// reloaded.
    ToNative,
}

/// A project's database member, as the copy addresses it on both sides.
///
/// The two sides share a port: the project's `.env` names it, the member
/// listens on it inside its pod, and the project's native instance IS the
/// installed service listening on it (ADR 0025).
#[derive(Debug, Clone, Copy)]
pub struct DatabaseMember<'a> {
    pub slug: &'a str,
    pub volume_key: &'a str,
    pub engine: DatabaseEngine,
    /// The major the member runs, which both sides share under the rule of
    /// same version — the backup file is keyed by it, like the volume.
    pub major: &'a str,
    pub port: u16,
    pub database: &'a str,
    /// The volume-scoped administrator the image bootstrapped, the only
    /// account that reaches the member's data whatever the project's `.env`
    /// says.
    pub administrator_password: &'a str,
}

/// One member's copy, everything its scripts need on both sides.
pub struct DataCopy<'a> {
    pub direction: CopyDirection,
    pub member: DatabaseMember<'a>,
    /// The address the member reaches the host loopback on, an OS constant
    /// the app injects (ADR 0025).
    pub gateway: &'a str,
    /// Where the target's backup lives for the length of the gesture.
    pub backup_dir: &'a Path,
    /// The project this member belongs to, which the progress events name.
    pub project_id: &'a str,
}

impl<'a> DataCopy<'a> {
    /// The copy a resolved pod's database needs at its switch, `None` when
    /// nothing can cross: a project with no database, a platform that runs
    /// no pod, or no native instance of the member's own major listening on
    /// the shared port — the rule of same version is what lets a logical
    /// copy cross (ADR 0025). The caller says so instead of copying.
    pub fn of_pod(
        pod: &'a ProjectPod,
        installed: &[ServiceVersion],
        direction: CopyDirection,
        backup_dir: &'a Path,
    ) -> Option<Self> {
        let database = pod.database.as_ref()?;
        let member = DatabaseMember {
            slug: &pod.slug,
            volume_key: &pod.volume_key,
            engine: database.engine,
            major: catalog::image_major(&database.image.tag),
            port: database.port,
            database: &database.database,
            administrator_password: &database.administrator_password,
        };
        if !copies_yet(member.engine) {
            return None;
        }
        native_instance(installed, member.engine, member.major, member.port)?;
        Some(Self {
            direction,
            member,
            gateway: Platform::current().host_gateway()?,
            backup_dir,
            project_id: &pod.project_id,
        })
    }
}

/// What a return to the Native mode needs, read once so the copy can point
/// into it: the plan has already installed and rewritten, so this reads the
/// state that plan settled — the `.env`'s port, the machine's instances —
/// and never what preceded it.
pub struct NativeReturnCopy {
    /// Where the member reaches the host loopback, settled at the read: a
    /// platform that runs no pod has no member to read from either.
    gateway: &'static str,
    slug: String,
    volume_key: String,
    engine: DatabaseEngine,
    major: String,
    port: u16,
    database: String,
    administrator_password: String,
    project_id: String,
}

impl NativeReturnCopy {
    /// `None` when nothing can cross: a project with no database, a pod
    /// that never deposited a database member, or no native instance of
    /// that member's own major on the port the `.env` names — the rule of
    /// same version, which the plan has already warned about (ADR 0025).
    pub fn read(inputs: &ProjectNativeInputs, reference_dir: &Path) -> Result<Option<Self>> {
        let (Some(derived), Some(gateway)) = (
            inputs.derived.database.as_ref(),
            Platform::current().host_gateway(),
        ) else {
            return Ok(None);
        };
        let Some((engine, major)) = inputs.deposited_database.clone() else {
            return Ok(None);
        };
        if engine != derived.engine || !copies_yet(engine) {
            return Ok(None);
        }
        if native_instance(&inputs.installed, engine, &major, derived.port).is_none() {
            return Ok(None);
        }
        // Read, never written: the administrator is bootstrapped with the
        // member's volume, so no file means no member ever ran — and a
        // fresh one here would hand the copy a credential no server knows.
        let Some(administrator_password) = database::recorded_administrator_password(
            reference_dir,
            &inputs.slug,
            &inputs.volume_key,
            engine,
            &major,
        )?
        else {
            return Ok(None);
        };
        Ok(Some(Self {
            gateway,
            administrator_password,
            slug: inputs.slug.clone(),
            volume_key: inputs.volume_key.clone(),
            engine,
            major,
            port: derived.port,
            database: derived.database.clone(),
            project_id: inputs.project_id.clone(),
        }))
    }

    /// This return as the copy takes it.
    pub fn copy<'a>(&'a self, backup_dir: &'a Path) -> DataCopy<'a> {
        DataCopy {
            direction: CopyDirection::ToNative,
            member: DatabaseMember {
                slug: &self.slug,
                volume_key: &self.volume_key,
                engine: self.engine,
                major: &self.major,
                port: self.port,
                database: &self.database,
                administrator_password: &self.administrator_password,
            },
            gateway: self.gateway,
            backup_dir,
            project_id: &self.project_id,
        }
    }
}

/// Copies a project's data into its member at the gesture that brings it
/// into the Container mode (ADR 0025), and at the retry of a gesture whose
/// copy could not land.
///
/// `entering` is that first condition: a redeposit, or a switch-on of a
/// project already in that mode, must never overwrite the volume the member
/// has been writing to. A project with nothing that can cross — no
/// database, an engine this frame does not drive yet, or no native instance
/// of the member's major on the shared port — switches without a copy, and
/// says so.
pub async fn copy_into_member(
    handles: &ModeHandles<'_, impl PodmanPort>,
    pod: &ProjectPod,
    unit_paths: &UnitPaths,
    entering: bool,
) -> Result<()> {
    let installed = datastore_repo::get_all_services(handles.pool)
        .await
        .map_err(|e| ServiceError::InvalidInput(e.to_string()))?;
    let Some(copy) = DataCopy::of_pod(
        pod,
        &installed,
        CopyDirection::ToContainer,
        &unit_paths.data_backup_dir,
    ) else {
        if entering {
            announce_skipped(handles.emitter, &pod.project_id, &pod.slug);
        }
        return Ok(());
    };
    if !entering && !copy_is_due(&copy) {
        return Ok(());
    }
    copy_database(handles.podman, &copy, handles.emitter).await
}

/// Copies a project's data back out of its pod, on the state the native
/// switch plan has just settled: the `.env` it rewrote and the instance it
/// installed, never what preceded them (ADR 0025).
///
/// A project with nothing that can cross comes back without a copy, which
/// the plan already announced and which this says again. A copy that fails
/// refuses the switch while the project still runs in its pod.
pub async fn copy_back_to_native(
    podman: &impl PodmanPort,
    pool: &SqlitePool,
    unit_paths: &UnitPaths,
    project_id: &str,
    emitter: &EventEmitter,
) -> Result<()> {
    let inputs = projects::native_plan_inputs(pool, &unit_paths.reference_dir, project_id).await?;
    let Some(read) = NativeReturnCopy::read(&inputs, &unit_paths.reference_dir)? else {
        announce_skipped(emitter, project_id, &inputs.slug);
        return Ok(());
    };
    copy_database(podman, &read.copy(&unit_paths.data_backup_dir), emitter).await
}

/// Says that this switch carried no data, so the developer knows the other
/// side is where their rows stayed. The closing event is the one the page
/// already listens to; nothing ever announced a phase for this copy.
fn announce_skipped(emitter: &EventEmitter, project_id: &str, slug: &str) {
    log::info!("[Mode] Project {slug} switched without a data copy");
    emitter.emit_serialized(
        events::MODE_DATA_COPY_COMPLETE,
        &typed_events::DataCopyComplete {
            project_id: project_id.to_string(),
            outcome: typed_events::DataCopyOutcome::Skipped,
        },
    );
}

/// Whether this frame already drives that engine. MariaDB alone for now:
/// PostgreSQL, the caches and MySQL come with #143, #144 and #145, and
/// until then a project on those engines switches WITHOUT a copy rather
/// than failing — the plan says so on the way back.
pub fn copies_yet(engine: DatabaseEngine) -> bool {
    engine == DatabaseEngine::MariaDb
}

/// The project's native instance, when it is the one a copy can cross to:
/// the installed service of the member's engine, listening on the port both
/// sides share, running the member's own major (ADR 0025).
pub fn native_instance<'a>(
    installed: &'a [ServiceVersion],
    engine: DatabaseEngine,
    major: &str,
    port: u16,
) -> Option<&'a ServiceVersion> {
    native_link::native_instance(
        installed,
        &[native_link::database_service_type(engine)],
        port,
    )
    .filter(|instance| instance.major == major)
}

/// What a script does to the member, which is also the sentence a failure
/// carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Dumps the target, gzipped and base64-encoded on standard output.
    Backup,
    /// Empties the target and reloads it from the source.
    Load,
    /// Reloads the target from the backup this gesture took.
    Restore,
}

impl Phase {
    /// What a failure of this phase leaves behind, which is the sentence
    /// the developer reads.
    fn detail(self, backup: &Path) -> String {
        match self {
            Self::Backup => "the target could not be saved".into(),
            Self::Load => "the data could not be copied".into(),
            Self::Restore => format!(
                "the target could not be reloaded from its backup, kept at {}",
                backup.display()
            ),
        }
    }

    fn announced(self) -> typed_events::DataCopyPhase {
        match self {
            Self::Backup => typed_events::DataCopyPhase::SavingTarget,
            Self::Load => typed_events::DataCopyPhase::Copying,
            Self::Restore => typed_events::DataCopyPhase::RestoringTarget,
        }
    }
}

/// Where the target's backup file lives: one per member, keyed like its
/// volume, so two projects — or one project's two majors — never collide.
fn backup_path(copy: &DataCopy<'_>) -> PathBuf {
    let member = &copy.member;
    let volume = catalog::member_volume_name(
        member.slug,
        member.volume_key,
        &format!(
            "{}{}",
            catalog::database_engine_key(member.engine),
            member.major
        ),
    );
    // The direction is in the name: a return that could not land must not
    // make the next redeposit copy the other way round.
    let direction = match copy.direction {
        CopyDirection::ToContainer => "to-container",
        CopyDirection::ToNative => "to-native",
    };
    copy.backup_dir.join(format!("{volume}.{direction}.sql.gz"))
}

/// Whether this copy still owes the project its data: the backup a failed
/// gesture could not consume is what says so, and a landed copy removes it.
///
/// The project's mode cannot answer this. A copy into the container fails
/// with the project ALREADY in that mode — every refusal is behind the mode
/// write by the time a member exists to copy into (review of PR #63) — so
/// the retry ADR 0025 promises would otherwise find nothing left to do.
pub fn copy_is_due(copy: &DataCopy<'_>) -> bool {
    backup_path(copy).exists()
}

/// Copies one project's database across its switch.
pub async fn copy_database(
    podman: &impl PodmanPort,
    copy: &DataCopy<'_>,
    emitter: &EventEmitter,
) -> Result<()> {
    // On the way back the member is the SOURCE, and a project whose pod is
    // switched off still carries its data out of it: the member runs for
    // the length of the copy and no longer, so a switch this copy refuses
    // leaves the pod exactly as it was (ADR 0025). The other direction has
    // just started the pod and reconciled the member's identity, which
    // already proved it active.
    let started = match copy.direction {
        CopyDirection::ToNative => start_member_if_stopped(podman, copy).await,
        CopyDirection::ToContainer => Ok(false),
    };
    let outcome = match started {
        Ok(started) => {
            let outcome = run_copy(podman, copy, emitter).await;
            if started {
                stop_member(podman, copy).await;
            }
            outcome
        }
        Err(failure) => Err(failure),
    };
    // Closed whatever happened, or the page would keep showing a phase
    // that is over.
    emitter.emit_serialized(
        events::MODE_DATA_COPY_COMPLETE,
        &typed_events::DataCopyComplete {
            project_id: copy.project_id.to_string(),
            outcome: if outcome.is_ok() {
                typed_events::DataCopyOutcome::Copied
            } else {
                typed_events::DataCopyOutcome::Failed
            },
        },
    );
    outcome
}

/// The member's own service, which the generator binds to its pod: starting
/// it starts the pod, stopping it leaves the pod's other members alone.
fn member_service(copy: &DataCopy<'_>) -> String {
    format!(
        "{}.service",
        catalog::project_database_container_name(copy.member.slug)
    )
}

/// Starts the member when it is not already running, answering whether
/// this gesture is the one that started it.
async fn start_member_if_stopped(podman: &impl PodmanPort, copy: &DataCopy<'_>) -> Result<bool> {
    let service = member_service(copy);
    let output = podman
        .systemctl_user(&["is-active", &service])
        .await
        .map_err(|_| failure(copy, "the member's activity could not be observed"))?;
    if output.stdout.trim() == "active" && output.success() {
        return Ok(false);
    }
    podman
        .systemctl_user(&["start", &service])
        .await
        .map_err(|_| failure(copy, "the member could not be started for the copy"))
        .and_then(|output| {
            if output.success() {
                Ok(true)
            } else {
                Err(failure(
                    copy,
                    "the member could not be started for the copy",
                ))
            }
        })
}

/// Puts the member back where the copy found it. A stop that does not land
/// never fails the copy: the data crossed, and the switch that follows
/// stops the pod anyway.
async fn stop_member(podman: &impl PodmanPort, copy: &DataCopy<'_>) {
    match podman
        .systemctl_user(&["stop", &member_service(copy)])
        .await
    {
        Ok(output) if output.success() => {}
        outcome => log::warn!(
            "[Mode] Member of {} not stopped after its copy: {outcome:?}",
            copy.member.slug
        ),
    }
}

async fn run_copy(
    podman: &impl PodmanPort,
    copy: &DataCopy<'_>,
    emitter: &EventEmitter,
) -> Result<()> {
    let backup = backup_path(copy);
    let encoded = run(podman, copy, emitter, Phase::Backup, None).await?;
    write_backup(&backup, &encoded)?;
    let outcome = run(podman, copy, emitter, Phase::Load, None)
        .await
        .map(|_| ());
    if outcome.is_ok() {
        // The data the copy replaced still lives on the source side, which
        // was only read: keeping the file would pile up a dump per project
        // and per gesture for nothing.
        remove_backup(&backup);
        return outcome;
    }
    run(podman, copy, emitter, Phase::Restore, Some(&encoded)).await?;
    outcome
}

/// Runs one phase's script in the member, with everything it says on
/// standard input: a credential on a command line would be readable in the
/// Machine's process list.
async fn run(
    podman: &impl PodmanPort,
    copy: &DataCopy<'_>,
    emitter: &EventEmitter,
    phase: Phase,
    backup: Option<&str>,
) -> Result<String> {
    emitter.emit_serialized(
        events::MODE_DATA_COPY_PROGRESS,
        &typed_events::DataCopyProgress {
            project_id: copy.project_id.to_string(),
            phase: phase.announced(),
        },
    );
    let script = match copy.member.engine {
        DatabaseEngine::MariaDb => mysql_script(copy, phase, backup),
        DatabaseEngine::MySql | DatabaseEngine::PostgreSql => {
            return Err(failure(copy, "this engine does not copy yet"));
        }
    };
    let output = podman
        .exec_with_input(
            &shell_quote(&catalog::project_database_container_name(copy.member.slug)),
            &["sh", "-s"],
            script.as_bytes(),
        )
        .await
        .map_err(|_| failure(copy, "the member could not be reached"))?;
    if !output.success() {
        return Err(failure(copy, &phase.detail(&backup_path(copy))));
    }
    Ok(output.stdout)
}

fn failure(copy: &DataCopy<'_>, detail: &str) -> ServiceError {
    ServiceError::DataCopyFailed {
        name: copy.member.slug.to_string(),
        detail: detail.to_string(),
    }
}

/// The backup travels base64-encoded — the transport reads standard output
/// as text — and is stored as the gzip stream it wraps.
fn write_backup(path: &Path, encoded: &str) -> Result<()> {
    let bytes = decode_base64(encoded)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, bytes)?;
    Ok(())
}

fn remove_backup(path: &Path) {
    if let Err(e) = std::fs::remove_file(path)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        log::warn!("[Mode] Backup {} not removed: {e}", path.display());
    }
}

/// Decodes what the member's `base64` wrote, line breaks included: the
/// coreutils default wraps at 76 columns and busybox has no `-w0`.
fn decode_base64(encoded: &str) -> Result<Vec<u8>> {
    use base64::Engine;
    let compact: String = encoded
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect();
    base64::engine::general_purpose::STANDARD
        .decode(compact)
        .map_err(|e| ServiceError::InitFailed(format!("unreadable database backup: {e}")))
}

/// Which end of the copy a client addresses. The target of a switch INTO
/// the container is the member, and so is the source of a switch back out
/// of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    /// The side being read, and never written.
    Source,
    /// The side being saved, emptied and reloaded.
    Target,
}

impl Side {
    fn is_the_member(self, direction: CopyDirection) -> bool {
        matches!(
            (direction, self),
            (CopyDirection::ToContainer, Self::Target) | (CopyDirection::ToNative, Self::Source)
        )
    }
}

/// How a client of the mysql family addresses one side.
fn mysql_client(copy: &DataCopy<'_>, program: &str, side: Side) -> String {
    let member = &copy.member;
    if side.is_the_member(copy.direction) {
        // `MARIADB_ROOT_HOST=localhost` keeps the member's administrator
        // off TCP, so it is reached over the container's own socket.
        format!(
            "MYSQL_PWD={} {program} --protocol=socket -u{NATIVE_ADMINISTRATOR}",
            shell_quote(member.administrator_password)
        )
    } else {
        // The native instance, joined through the host gateway on the very
        // port the project's `.env` names, with the passwordless superuser
        // Fadogen's installation leaves.
        format!(
            "{program} --protocol=tcp -h {} -P{} -u{NATIVE_ADMINISTRATOR}",
            shell_quote(copy.gateway),
            member.port
        )
    }
}

/// The dump options: a consistent snapshot of an InnoDB schema, its
/// routines, triggers and events, with binary columns hex-encoded.
const MYSQL_DUMP_OPTIONS: &str =
    "--single-transaction --skip-lock-tables --routines --triggers --events --hex-blob";

/// Waits for one side to answer before touching it: a member this gesture
/// has just started, or a native instance the plan has just installed, both
/// accept a socket well before they serve. `mariadb-admin ping` answers on
/// reachability alone, so it needs no credential of its own.
fn mysql_ready(copy: &DataCopy<'_>, name: &str, side: Side) -> String {
    format!(
        "{name}() {{ {} ping >/dev/null 2>&1; }}\ni=0\nuntil {name}; do i=$((i+1)); [ \"$i\" -lt 60 ] \
         || exit 10; sleep 1; done\n",
        mysql_client(copy, "mariadb-admin", side)
    )
}

/// A dump whose own failure would otherwise be swallowed: a POSIX shell has
/// no `pipefail`, and a truncated stream loads without complaint.
const MYSQL_DUMP_RECEIPT: &str = "/tmp/fadogen-dump.rc";

fn mysql_dump_pipe(dump: &str, database: &str, into: &str) -> String {
    format!(
        "rm -f {MYSQL_DUMP_RECEIPT}\n{{ {dump} {MYSQL_DUMP_OPTIONS} --databases {} || echo failed > \
         {MYSQL_DUMP_RECEIPT}; }} | {into}\n[ ! -s {MYSQL_DUMP_RECEIPT} ] || exit 21\n",
        shell_quote(database)
    )
}

fn mysql_script(copy: &DataCopy<'_>, phase: Phase, backup: Option<&str>) -> String {
    let database = copy.member.database;
    let target = mysql_client(copy, "mariadb", Side::Target);
    let dump_program = "mariadb-dump";
    let quoted = mysql_identifier(database);
    let ready_target = mysql_ready(copy, "target_ready", Side::Target);
    // A target with no database yet — a freshly installed native instance —
    // is saved as an empty one rather than refusing the switch.
    let ensure = mysql_statement(
        &format!("CREATE DATABASE IF NOT EXISTS {quoted};\n"),
        &target,
    );
    let empty = mysql_statement(
        &format!("DROP DATABASE IF EXISTS {quoted};\nCREATE DATABASE {quoted};\n"),
        &target,
    );
    match phase {
        Phase::Backup => format!(
            "set -eu\n{ready_target}{ensure}{}",
            mysql_dump_pipe(
                &mysql_client(copy, dump_program, Side::Target),
                database,
                "gzip | base64"
            )
        ),
        Phase::Load => format!(
            "set -eu\n{ready_target}{}{empty}{}",
            mysql_ready(copy, "source_ready", Side::Source),
            mysql_dump_pipe(
                &mysql_client(copy, dump_program, Side::Source),
                database,
                &target
            )
        ),
        // The heredoc's delimiter cannot appear in its body: the backup
        // reached the host through `decode_base64`, which refuses anything
        // outside the base64 alphabet — and `FADOGEN_BACKUP` carries an
        // underscore. A backup that could close the heredoc never became a
        // backup at all.
        Phase::Restore => format!(
            "set -eu\n{ready_target}{}base64 -d <<'FADOGEN_BACKUP' | gzip -d | {target}\n{}\n\
             FADOGEN_BACKUP\n",
            mysql_statement(&format!("DROP DATABASE IF EXISTS {quoted};\n"), &target),
            backup.unwrap_or_default()
        ),
    }
}

/// One SQL payload handed to a client, quoted whole before the shell ever
/// sees it — exactly as the identity reconciliation does.
///
/// The database name comes from the project's `.env`, which the developer
/// does not always write themselves, and a name carrying a quote would
/// otherwise close the literal and run the rest as commands. The member
/// reaches the shared native instance as a passwordless superuser, so that
/// would reach every other project's data.
fn mysql_statement(sql: &str, client: &str) -> String {
    format!("printf '%s' {} | {client}\n", shell_quote(sql))
}

fn mysql_identifier(value: &str) -> String {
    format!("`{}`", value.replace('`', "``"))
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::domain::units::catalog::DatabaseEngine;
    use crate::infra::podman::{
        CommandOutput,
        fake::{PodmanCall, ScriptedPodman},
    };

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
            administrator_password: "admin-secret",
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

    #[tokio::test]
    async fn a_copy_into_the_container_saves_the_member_before_loading_the_native_data() {
        // The target is dumped under the app's data directory first, then
        // emptied and reloaded from the source, which is only ever read
        // (ADR 0025). A successful copy keeps no backup: the data it
        // replaced still lives on the source side.
        let dir = tempfile::tempdir().unwrap();
        let podman = ScriptedPodman::new()
            .ssh_output(output(0, "H4sIAAAAAAAAA+3BMQ==\n"))
            .ssh_output(output(0, ""));

        copy_database(
            &podman,
            &DataCopy {
                direction: CopyDirection::ToContainer,
                member: member(),
                gateway: "host.containers.internal",
                backup_dir: dir.path(),
                project_id: "ab123456",
            },
            &silent_emitter(),
        )
        .await
        .expect("the copy succeeds");

        let calls = podman.calls();
        assert_eq!(calls.len(), 2);
        // The backup reads the target — the member, over its own socket,
        // the only way its root account is reachable.
        let backup = script(&calls[0]);
        assert!(backup.contains("mariadb-dump"));
        assert!(backup.contains("--protocol=socket"));
        assert!(!backup.contains("host.containers.internal"));
        // The load empties the target and reads the source through the host
        // gateway, both clients running inside the member.
        let load = script(&calls[1]);
        assert!(load.contains("DROP DATABASE IF EXISTS `app`"));
        assert!(load.contains("-h 'host.containers.internal'"));
        assert!(
            !load.contains("DROP DATABASE IF EXISTS `app`;\nDROP"),
            "the source side is only ever read"
        );
        assert!(
            std::fs::read_dir(dir.path()).is_ok_and(|mut entries| entries.next().is_none()),
            "a successful copy leaves no backup behind"
        );
    }

    #[tokio::test]
    async fn a_copy_that_fails_reloads_the_target_from_its_backup() {
        // The gesture never leaves a half-loaded target behind: the backup
        // taken first is fed back in, and the copy's own failure is what
        // surfaces (ADR 0025).
        let dir = tempfile::tempdir().unwrap();
        let podman = ScriptedPodman::new()
            .ssh_output(output(0, "H4sIAAAAAAAAA+3BMQ==\n"))
            .ssh_output(output(21, ""))
            .ssh_output(output(0, ""));

        let failure = copy_database(
            &podman,
            &DataCopy {
                direction: CopyDirection::ToContainer,
                member: member(),
                gateway: "host.containers.internal",
                backup_dir: dir.path(),
                project_id: "ab123456",
            },
            &silent_emitter(),
        )
        .await
        .expect_err("the copy fails");
        assert!(
            failure.to_string().contains("copied"),
            "the copy's own failure surfaces, not the restore's success: {failure}"
        );

        let calls = podman.calls();
        assert_eq!(calls.len(), 3);
        let restore = script(&calls[2]);
        assert!(
            restore.contains("H4sIAAAAAAAAA+3BMQ=="),
            "the backup goes back in"
        );
        assert!(restore.contains("--protocol=socket"), "into the target");
        // The backup outlives the failed gesture: the developer retries, or
        // switches without a copy, and the file is what the next gesture
        // overwrites.
        assert!(
            dir.path()
                .join("fadogen-app-ab123456-mariadb11-data.to-container.sql.gz")
                .is_file()
        );
    }

    #[tokio::test]
    async fn a_restore_that_fails_too_surfaces_over_the_copy() {
        // The target is then neither the source's data nor its own: that is
        // the failure the developer has to see.
        let dir = tempfile::tempdir().unwrap();
        let podman = ScriptedPodman::new()
            .ssh_output(output(0, "H4sIAAAAAAAAA+3BMQ==\n"))
            .ssh_output(output(21, ""))
            .ssh_output(output(1, ""));

        let failure = copy_database(
            &podman,
            &DataCopy {
                direction: CopyDirection::ToContainer,
                member: member(),
                gateway: "host.containers.internal",
                backup_dir: dir.path(),
                project_id: "ab123456",
            },
            &silent_emitter(),
        )
        .await
        .expect_err("the copy fails");
        assert!(failure.to_string().contains("backup"), "{failure}");
    }

    /// The phases are asserted on their own test; everywhere else the
    /// events are noise.
    fn silent_emitter() -> EventEmitter {
        Arc::new(|_: &str, _: serde_json::Value| {})
    }

    #[tokio::test]
    async fn the_copy_back_runs_a_stopped_member_and_leaves_it_as_it_found_it() {
        // A project whose pod is switched off still carries its data out of
        // it: the member runs for the length of the copy and no longer, so
        // a refused switch leaves the pod exactly as it was (ADR 0025).
        let dir = tempfile::tempdir().unwrap();
        let podman = ScriptedPodman::new()
            .ssh_output(output(3, "inactive\n"))
            .ssh_output(output(0, ""))
            .ssh_output(output(0, "H4sIAAAAAAAAA+3BMQ==\n"))
            .ssh_output(output(0, ""))
            .ssh_output(output(0, ""));

        copy_database(
            &podman,
            &DataCopy {
                direction: CopyDirection::ToNative,
                member: member(),
                gateway: "host.containers.internal",
                backup_dir: dir.path(),
                project_id: "ab123456",
            },
            &silent_emitter(),
        )
        .await
        .expect("the copy succeeds");

        let calls = podman.calls();
        assert_eq!(calls.len(), 5);
        assert_eq!(
            calls[0],
            PodmanCall::ssh(&["systemctl", "--user", "is-active", "fadogen-app-db.service"])
        );
        assert_eq!(
            calls[1],
            PodmanCall::ssh(&["systemctl", "--user", "start", "fadogen-app-db.service"])
        );
        // The backup reads the target, which on the way back is the native
        // instance, through the host gateway.
        assert!(script(&calls[2]).contains("-h 'host.containers.internal'"));
        assert!(script(&calls[3]).contains("--protocol=socket"));
        assert_eq!(
            calls[4],
            PodmanCall::ssh(&["systemctl", "--user", "stop", "fadogen-app-db.service"])
        );
    }

    #[tokio::test]
    async fn the_copy_back_leaves_a_running_member_running() {
        // The member was already up: the gesture that follows is what stops
        // it, and stopping it here would take the project's pod down under
        // a switch that may yet be refused.
        let dir = tempfile::tempdir().unwrap();
        let podman = ScriptedPodman::new()
            .ssh_output(output(0, "active\n"))
            .ssh_output(output(0, "H4sIAAAAAAAAA+3BMQ==\n"))
            .ssh_output(output(0, ""));

        copy_database(
            &podman,
            &DataCopy {
                direction: CopyDirection::ToNative,
                member: member(),
                gateway: "host.containers.internal",
                backup_dir: dir.path(),
                project_id: "ab123456",
            },
            &silent_emitter(),
        )
        .await
        .expect("the copy succeeds");

        assert_eq!(podman.calls().len(), 3);
    }

    /// The plan's inputs for a project whose `.env` names a MariaDB on
    /// `env_port`, with `installed` as the machine's native services.
    fn native_inputs(env_port: u16, installed: Vec<ServiceVersion>) -> ProjectNativeInputs {
        ProjectNativeInputs {
            project_path: PathBuf::from("/tmp/app"),
            project_id: "ab123456".into(),
            slug: "app".into(),
            volume_key: "ab123456".into(),
            derived: crate::domain::services::mode::env_services::derive_services(
                &format!(
                    "DB_CONNECTION=mariadb\nDB_PORT={env_port}\nDB_DATABASE=app\n\
                     DB_USERNAME=app\nDB_PASSWORD=secret\n"
                ),
                crate::domain::services::mode::env_services::Dialect::Laravel,
            ),
            installed,
            deposited_database: Some((DatabaseEngine::MariaDb, "11".into())),
            deposited_cache: None,
        }
    }

    fn installed_mariadb(major: &str, port: u16) -> ServiceVersion {
        ServiceVersion::new(
            crate::domain::services::datastore::model::ServiceType::MariaDB,
            major,
            "0.0.0",
            "sha",
            port,
        )
    }

    #[test]
    fn the_return_copy_reads_the_state_the_plan_has_just_settled() {
        // The `.env` was rewritten and the instance installed before this
        // point: the copy addresses the port the file now names, on the
        // member's own major, with the administrator that member's volume
        // was bootstrapped with (ADR 0025).
        let dir = tempfile::tempdir().unwrap();
        let inputs = native_inputs(3307, vec![installed_mariadb("11", 3307)]);
        // The member's volume was bootstrapped, so its credential is on
        // disk: that is what the copy reads.
        let bootstrapped = database::administrator_password(
            dir.path(),
            "app",
            "ab123456",
            DatabaseEngine::MariaDb,
            "11",
        )
        .unwrap();
        let read = NativeReturnCopy::read(&inputs, dir.path())
            .unwrap()
            .expect("the data can cross");
        let copy = read.copy(dir.path());
        assert_eq!(copy.direction, CopyDirection::ToNative);
        assert_eq!(copy.member.port, 3307);
        assert_eq!(copy.member.major, "11");
        assert_eq!(copy.member.database, "app");
        assert_eq!(copy.member.administrator_password, bootstrapped);
    }

    #[test]
    fn nothing_crosses_back_to_an_instance_of_another_major() {
        // The rule of same version is what lets a logical copy cross: the
        // plan warned, and the switch goes through without a copy.
        let dir = tempfile::tempdir().unwrap();
        let inputs = native_inputs(3307, vec![installed_mariadb("12", 3307)]);
        assert!(
            NativeReturnCopy::read(&inputs, dir.path())
                .unwrap()
                .is_none()
        );
        // Nor to a machine where the instance moved off the `.env` port.
        let inputs = native_inputs(3307, vec![installed_mariadb("11", 3306)]);
        assert!(
            NativeReturnCopy::read(&inputs, dir.path())
                .unwrap()
                .is_none()
        );
        // Nor for a project whose pod never deposited a database member.
        let mut inputs = native_inputs(3307, vec![installed_mariadb("11", 3307)]);
        inputs.deposited_database = None;
        assert!(
            NativeReturnCopy::read(&inputs, dir.path())
                .unwrap()
                .is_none()
        );
    }

    /// Every event the copy emitted, in order.
    type RecordedEvents = Arc<Mutex<Vec<(String, serde_json::Value)>>>;

    #[tokio::test]
    async fn a_database_name_cannot_break_out_of_the_copy_scripts() {
        // The name comes from the project's `.env`, which the developer
        // does not always write themselves. The member reaches the shared
        // native instance as a passwordless superuser, so a name escaping
        // its quotes would reach every other project's data.
        let dir = tempfile::tempdir().unwrap();
        // A file is the witness, not a word on standard output: the client
        // legitimately prints the whole name back, escaped or not.
        let witness = dir.path().join("broke-out");
        let hostile = format!("x'; touch {}; #", witness.display());
        let hostile = hostile.as_str();
        let mut member = member();
        member.database = hostile;
        let copy = DataCopy {
            direction: CopyDirection::ToContainer,
            member,
            gateway: "host.containers.internal",
            backup_dir: dir.path(),
            project_id: "ab123456",
        };
        for phase in [Phase::Backup, Phase::Load, Phase::Restore] {
            // The clients are replaced by `cat`, so what the shell hands
            // the server is what comes back on standard output: anything
            // the name managed to execute would show up there too.
            let script = mysql_script(&copy, phase, Some("QkFDS1VQ"))
                .replace(&mysql_client(&copy, "mariadb", Side::Target), "cat")
                .replace(&mysql_client(&copy, "mariadb", Side::Source), "cat")
                .replace(&mysql_client(&copy, "mariadb-dump", Side::Target), "true")
                .replace(&mysql_client(&copy, "mariadb-dump", Side::Source), "true")
                .replace(&mysql_client(&copy, "mariadb-admin", Side::Target), "true")
                .replace(&mysql_client(&copy, "mariadb-admin", Side::Source), "true");
            let output = tokio::process::Command::new("sh")
                .arg("-c")
                .arg(&script)
                .output()
                .await
                .unwrap();
            let printed = String::from_utf8_lossy(&output.stdout);
            assert!(
                !witness.exists(),
                "{phase:?} ran the name instead of quoting it: {printed}"
            );
            assert!(
                printed.contains(hostile),
                "{phase:?} must still address the database it was given: {printed}"
            );
        }
    }

    #[test]
    fn an_engine_this_ticket_has_not_wired_yet_crosses_without_a_copy() {
        // The frame is shared but only MariaDB is wired on it: a project on
        // another engine switches WITHOUT a copy, which #143 and #145 then
        // make cross. Refusing at the door is what makes that a switch and
        // not a failure.
        let dir = tempfile::tempdir().unwrap();
        let mut inputs = native_inputs(3307, vec![installed_mariadb("11", 3307)]);
        for engine in [DatabaseEngine::PostgreSql, DatabaseEngine::MySql] {
            inputs.deposited_database = Some((engine, "11".into()));
            assert!(
                NativeReturnCopy::read(&inputs, dir.path())
                    .unwrap()
                    .is_none(),
                "{engine:?} must not be handed a copy it cannot run"
            );
        }
    }

    #[test]
    fn a_member_whose_administrator_was_never_written_crosses_nothing() {
        // The administrator is bootstrapped with the member's volume: no
        // file means no member ever ran, so there is nothing to read. Making
        // a fresh one here would hand the copy a credential no server knows.
        let dir = tempfile::tempdir().unwrap();
        let inputs = native_inputs(3307, vec![installed_mariadb("11", 3307)]);
        assert!(
            NativeReturnCopy::read(&inputs, dir.path())
                .unwrap()
                .is_none()
        );
        assert!(
            !dir.path().join(".database").exists(),
            "reading a plan must not write a credential"
        );
        // With the member's own credential on disk, the copy is built.
        let expected = database::administrator_password(
            dir.path(),
            "app",
            "ab123456",
            DatabaseEngine::MariaDb,
            "11",
        )
        .unwrap();
        let read = NativeReturnCopy::read(&inputs, dir.path())
            .unwrap()
            .expect("the data can cross");
        assert_eq!(
            read.copy(dir.path()).member.administrator_password,
            expected
        );
    }

    #[tokio::test]
    async fn a_backup_left_by_a_failed_copy_is_what_makes_the_retry_copy_again() {
        // The gesture that failed left the project in the Container mode,
        // so its mode no longer says a copy is due: the backup it could not
        // consume does, and only for the direction that took it (ADR 0025).
        let dir = tempfile::tempdir().unwrap();
        let copy = DataCopy {
            direction: CopyDirection::ToContainer,
            member: member(),
            gateway: "host.containers.internal",
            backup_dir: dir.path(),
            project_id: "ab123456",
        };
        assert!(!copy_is_due(&copy));

        let podman = ScriptedPodman::new()
            .ssh_output(output(0, "H4sIAAAAAAAAA+3BMQ==\n"))
            .ssh_output(output(21, ""))
            .ssh_output(output(0, ""));
        copy_database(&podman, &copy, &silent_emitter())
            .await
            .expect_err("the copy fails");
        assert!(copy_is_due(&copy), "the retry must copy again");

        // The other direction's own failure never triggers the way in: a
        // refused return would otherwise overwrite the member at the next
        // redeposit.
        let back = DataCopy {
            direction: CopyDirection::ToNative,
            ..copy
        };
        assert!(!copy_is_due(&back) || backup_path(&back) != backup_path(&copy));

        let podman = ScriptedPodman::new()
            .ssh_output(output(0, "H4sIAAAAAAAAA+3BMQ==\n"))
            .ssh_output(output(0, ""));
        copy_database(&podman, &copy, &silent_emitter())
            .await
            .expect("the retry succeeds");
        assert!(!copy_is_due(&copy), "a landed copy is no longer due");
    }

    fn recording_emitter() -> (EventEmitter, RecordedEvents) {
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink = events.clone();
        let emitter: EventEmitter = Arc::new(move |event: &str, payload: serde_json::Value| {
            sink.lock().unwrap().push((event.to_string(), payload));
        });
        (emitter, events)
    }

    #[tokio::test]
    async fn the_copy_announces_each_phase_and_always_closes() {
        // A logical dump never announces its size, so the copy names what
        // it is doing instead of counting bytes. The closing event fires
        // whatever the outcome, or the display would hang on a failure.
        let dir = tempfile::tempdir().unwrap();
        let copy = DataCopy {
            direction: CopyDirection::ToContainer,
            member: member(),
            gateway: "host.containers.internal",
            backup_dir: dir.path(),
            project_id: "ab123456",
        };

        let podman = ScriptedPodman::new()
            .ssh_output(output(0, "H4sIAAAAAAAAA+3BMQ==\n"))
            .ssh_output(output(0, ""));
        let (emitter, events) = recording_emitter();
        copy_database(&podman, &copy, &emitter).await.unwrap();
        let phases: Vec<(String, String)> = events
            .lock()
            .unwrap()
            .iter()
            .map(|(event, payload)| {
                (
                    event.clone(),
                    payload["phase"].as_str().unwrap_or_default().to_string(),
                )
            })
            .collect();
        assert_eq!(
            phases,
            vec![
                (
                    events::MODE_DATA_COPY_PROGRESS.into(),
                    "savingTarget".into()
                ),
                (events::MODE_DATA_COPY_PROGRESS.into(), "copying".into()),
                (events::MODE_DATA_COPY_COMPLETE.into(), String::new()),
            ]
        );

        let podman = ScriptedPodman::new()
            .ssh_output(output(0, "H4sIAAAAAAAAA+3BMQ==\n"))
            .ssh_output(output(21, ""))
            .ssh_output(output(0, ""));
        let (emitter, events) = recording_emitter();
        copy_database(&podman, &copy, &emitter).await.unwrap_err();
        let phases: Vec<String> = events
            .lock()
            .unwrap()
            .iter()
            .map(|(event, payload)| match payload["phase"].as_str() {
                Some(phase) => phase.to_string(),
                None => event.clone(),
            })
            .collect();
        assert_eq!(
            phases,
            vec![
                "savingTarget",
                "copying",
                "restoringTarget",
                events::MODE_DATA_COPY_COMPLETE,
            ]
        );
    }
}

/// The copy against the real pinned images, one container playing the pod's
/// member and another playing the native instance. Run only on an ephemeral
/// CI host: it starts servers, and the production transport remains
/// [`PodmanPort`].
#[cfg(test)]
mod image_tests {
    use std::process::Stdio;

    use tokio::io::AsyncWriteExt;

    use super::*;
    use crate::domain::units::catalog::{self, ProjectDatabase};
    use crate::infra::podman::{CommandOutput, Machine};
    use crate::shared::event_emitter::EventEmitter;

    /// The two servers and the network that joins them, removed whatever
    /// the test does.
    struct CopyBench {
        /// The member of the project's pod, where every client runs.
        member: String,
        /// The stand-in for the project's native instance: the same engine,
        /// with the passwordless superuser Fadogen's installation leaves.
        native: String,
        network: String,
    }

    impl Drop for CopyBench {
        fn drop(&mut self) {
            for name in [&self.member, &self.native] {
                let _ = std::process::Command::new("podman")
                    .args(["rm", "--force", "--volumes", name])
                    .output();
            }
            let _ = std::process::Command::new("podman")
                .args(["network", "rm", "--force", &self.network])
                .output();
        }
    }

    /// Only the member is ever executed in, which is the copy's own rule;
    /// `is-active` answers for a container that really is running.
    impl PodmanPort for CopyBench {
        async fn client_version(&self) -> crate::infra::podman::Result<Option<String>> {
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
        async fn ssh(
            &self,
            command: &[&str],
            _: Option<&[u8]>,
        ) -> crate::infra::podman::Result<CommandOutput> {
            assert_eq!(
                command[..3],
                ["systemctl", "--user", "is-active"],
                "the copy drives nothing else outside the member"
            );
            Ok(CommandOutput {
                code: Some(0),
                stdout: "active\n".into(),
                stderr: String::new(),
            })
        }
        async fn exec_with_input(
            &self,
            _: &str,
            command: &[&str],
            stdin: &[u8],
        ) -> crate::infra::podman::Result<CommandOutput> {
            Ok(exec_in(&self.member, command, stdin).await)
        }
    }

    async fn exec_in(container: &str, command: &[&str], stdin: &[u8]) -> CommandOutput {
        let mut child = tokio::process::Command::new("podman")
            .args(["exec", "-i", container])
            .args(command)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("podman exec");
        let mut input = child.stdin.take().expect("stdin");
        input.write_all(stdin).await.expect("write stdin");
        input.shutdown().await.expect("close stdin");
        drop(input);
        child.wait_with_output().await.expect("exec output").into()
    }

    /// One SQL statement run as the superuser of `container`, `password`
    /// empty for the native stand-in.
    async fn admin_sql(container: &str, password: &str, port: u16, sql: &str) -> CommandOutput {
        let script = format!(
            "printf '%s' {} | MYSQL_PWD={} mariadb --protocol=tcp -h127.0.0.1 -P{port} -uroot \
             --binary-mode --batch --skip-column-names\n",
            shell_quote(sql),
            shell_quote(password)
        );
        exec_in(container, &["sh", "-s"], script.as_bytes()).await
    }

    async fn wait_ready(container: &str, port: u16) {
        for _ in 0..60 {
            let output = exec_in(
                container,
                &["sh", "-s"],
                format!("mariadb-admin --protocol=tcp -h127.0.0.1 -P{port} ping\n").as_bytes(),
            )
            .await;
            if output.success() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
        panic!("{container} never became ready");
    }

    /// The table's checksum, the independent answer both sides must agree
    /// on.
    async fn checksum(container: &str, password: &str, port: u16, database: &str) -> String {
        let output = admin_sql(
            container,
            password,
            port,
            &format!("CHECKSUM TABLE `{database}`.`durable` EXTENDED;"),
        )
        .await;
        assert!(
            output.success(),
            "checksum in {container}: {}",
            output.stderr
        );
        output.stdout.trim().to_string()
    }

    fn silent_emitter() -> EventEmitter {
        std::sync::Arc::new(|_: &str, _: serde_json::Value| {})
    }

    #[tokio::test]
    #[ignore = "requires an explicitly isolated Podman host; CI runs it"]
    async fn a_mariadb_project_carries_its_data_across_both_switches() {
        assert_eq!(
            std::env::var("FADOGEN_DISPOSABLE_DATABASE_TESTS").as_deref(),
            Ok("1")
        );
        let dir = tempfile::tempdir().unwrap();
        let suffix = uuid::Uuid::new_v4().simple().to_string();
        let slug = format!("copy{}", &suffix[..8]);
        let major = catalog::highest_database_major(DatabaseEngine::MariaDb);
        let port = 3306;
        let database = "app";
        let administrator_password = database::administrator_password(
            dir.path(),
            &slug,
            "test",
            DatabaseEngine::MariaDb,
            major,
        )
        .unwrap();
        let bench = CopyBench {
            member: catalog::project_database_container_name(&slug),
            native: format!("fadogen-native-{suffix}"),
            network: format!("fadogen-copy-{suffix}"),
        };
        assert!(
            std::process::Command::new("podman")
                .args(["network", "create", &bench.network])
                .output()
                .unwrap()
                .status
                .success()
        );

        // The member, exactly as the catalog renders it for a project.
        let db = ProjectDatabase {
            administrator_password: administrator_password.clone(),
            engine: DatabaseEngine::MariaDb,
            image: catalog::database_image(DatabaseEngine::MariaDb, major).unwrap(),
            port,
            database: database.into(),
            username: "app".into(),
            password: "secret".into(),
            options: vec![],
            url_scheme: None,
        };
        let spec = catalog::ProjectPodSpec {
            slug: &slug,
            path: Path::new("/tmp"),
            webroot: Path::new("/tmp/public"),
            php_version: "8.4",
            php_config: crate::domain::services::php::model::PhpConfig::default(),
            container_port: 18080,
            enabled: true,
            octane: false,
            volume_key: "test",
            host_gateway: Some("host.containers.internal"),
            database: Some(&db),
            cache: None,
            typesense: false,
            s3_endpoint: None,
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

        // The stand-in for the native instance: same engine and major, the
        // passwordless superuser, reachable over TCP the way the host's own
        // instance is through the gateway.
        assert!(
            tokio::process::Command::new("podman")
                .args([
                    "run",
                    "--detach",
                    "--network",
                    &bench.network,
                    "--name",
                    &bench.native,
                    "--env",
                    "MARIADB_ALLOW_EMPTY_ROOT_PASSWORD=1",
                    "--env",
                    "MARIADB_ROOT_HOST=%",
                    "--env",
                    &format!("MYSQL_TCP_PORT={port}"),
                    &catalog::database_image(DatabaseEngine::MariaDb, major)
                        .unwrap()
                        .reference(),
                ])
                .output()
                .await
                .unwrap()
                .status
                .success()
        );
        wait_ready(&bench.member, port).await;
        wait_ready(&bench.native, port).await;

        // The project's data, on the native side it is about to leave.
        assert!(
            admin_sql(
                &bench.native,
                "",
                port,
                &format!(
                    "CREATE DATABASE `{database}`; CREATE TABLE `{database}`.`durable` (id INT \
                     PRIMARY KEY, label VARCHAR(64)); INSERT INTO `{database}`.`durable` VALUES \
                     (1, 'native'), (2, 'data');"
                ),
            )
            .await
            .success()
        );
        let native_checksum = checksum(&bench.native, "", port, database).await;

        let member = DatabaseMember {
            slug: &slug,
            volume_key: "test",
            engine: DatabaseEngine::MariaDb,
            major,
            port,
            database,
            administrator_password: &administrator_password,
        };
        let backups = dir.path().join("data-backups");
        let into_container = DataCopy {
            direction: CopyDirection::ToContainer,
            member,
            gateway: &bench.native,
            backup_dir: &backups,
            project_id: "test",
        };
        copy_database(&bench, &into_container, &silent_emitter())
            .await
            .expect("the data crosses into the member");
        assert_eq!(
            checksum(&bench.member, &administrator_password, port, database).await,
            native_checksum,
            "the member holds exactly what the native instance held"
        );
        assert!(
            !backups
                .join(format!("fadogen-{slug}-test-mariadb{major}-data.sql.gz"))
                .exists(),
            "a successful copy leaves no backup behind"
        );

        // The project works in its pod, then comes back: what it wrote
        // there travels the other way, and the native side ends up holding
        // exactly the member's rows.
        assert!(
            admin_sql(
                &bench.member,
                &administrator_password,
                port,
                &format!("INSERT INTO `{database}`.`durable` VALUES (3, 'written in the pod');"),
            )
            .await
            .success()
        );
        let member_checksum =
            checksum(&bench.member, &administrator_password, port, database).await;
        assert_ne!(member_checksum, native_checksum);
        copy_database(
            &bench,
            &DataCopy {
                direction: CopyDirection::ToNative,
                ..into_container
            },
            &silent_emitter(),
        )
        .await
        .expect("the data crosses back");
        assert_eq!(
            checksum(&bench.native, "", port, database).await,
            member_checksum,
            "the native instance holds exactly what the member held"
        );
        assert_eq!(
            checksum(&bench.member, &administrator_password, port, database).await,
            member_checksum,
            "the source side is only ever read"
        );

        // The identity the reconciliation created survives the copy: the
        // project's own login still reaches its database.
        let probe = exec_in(
            &bench.member,
            &["sh", "-s"],
            format!(
                "printf 'SELECT COUNT(*) FROM `durable`;\\n' | MYSQL_PWD=secret mariadb \
                 --protocol=tcp -h127.0.0.1 -P{port} -uapp --database={database} --batch \
                 --skip-column-names\n"
            )
            .as_bytes(),
        )
        .await;
        assert!(probe.success(), "the project's own login: {}", probe.stderr);
        assert_eq!(probe.stdout.trim(), "3");
    }
}
