//! The logical copy of a project's data at its mode switch (ADR 0025).
//!
//! Each mode keeps its own storage, the shared native instances on one
//! side, the pod's volumes on the other, and a switch carries the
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
//! ever read. A copy that fails reloads the target from that backup, and one
//! that lands leaves it beside the others, one per member and direction: what
//! the target held is replaced, never lost.

use std::path::{Path, PathBuf};

use sqlx::SqlitePool;

use crate::domain::projects::DevMode;
use crate::domain::services::datastore::model::{ServiceType, ServiceVersion};
use crate::domain::services::datastore::repository as datastore_repo;
use crate::domain::services::error::{Result, ServiceError};
use crate::domain::services::mode::cache_copy::{self, CacheCopy, NativeReturnCache, copy_cache};
use crate::domain::services::mode::copy_due::{self, CopyMember};
use crate::domain::services::mode::copy_witness;
use crate::domain::services::mode::database::{self, MysqlClient};
use crate::domain::services::mode::engine::Platform;
use crate::domain::services::mode::manager::ModeHandles;
use crate::domain::services::mode::member_wait::{self, Settled, Unsettled};
use crate::domain::services::mode::model::UnitPaths;
use crate::domain::services::mode::native_link;
use crate::domain::services::mode::projects::{self, ProjectNativeInputs, ProjectPod};
use crate::domain::units::catalog::{self, DatabaseEngine};
use crate::infra::podman::PodmanPort;
use crate::shared::constants::events;
use crate::shared::event_emitter::EventEmitter;
use crate::shared::events as typed_events;
use crate::shared::shell::{Script, shell_quote};

mod execution;
mod mysql;
mod postgres;
mod project;

pub(super) use execution::run_member_copy;
use mysql::{mysql_database_probe, mysql_script};
use postgres::{postgres_extensions_probe, postgres_script, superuser_extensions};
pub use project::{
    CopyOccasion, OwedCopies, copy_back_to_native, copy_into_member, keep_member_data,
};
#[cfg(test)]
use {execution::decode_base64, postgres::POSTGRES_SQL_PREAMBLE, project::ProjectCopy};

/// The login Fadogen's native database instances answer on: every engine
/// is initialized with a passwordless superuser, which is what a project's
/// `.env` is given at creation
/// ([`ServiceType::default_credentials`](crate::domain::services::datastore::model::ServiceType::default_credentials)).
/// A project written elsewhere may name another login, which the way back
/// gives access to the database it reloads.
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

impl CopyDirection {
    /// How a backup file names this direction. The direction is in the
    /// name because a return that could not land must not make the next
    /// redeposit copy the other way round.
    pub(super) fn in_backup_name(self) -> &'static str {
        match self {
            Self::ToContainer => "to-container",
            Self::ToNative => "to-native",
        }
    }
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
    /// same version, the backup file is keyed by it, like the volume.
    pub major: &'a str,
    pub port: u16,
    pub database: &'a str,
    /// The login the project's `.env` connects as, on both sides. The
    /// identity reconciliation gives the member its own; the way back gives
    /// it access to the native instance (issue #762).
    pub username: &'a str,
    pub password: &'a str,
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
    /// How long the member may take to start, which bounds the wait of a
    /// copy into the container. `None` on the way back, where the gesture
    /// starts the member itself.
    pub member_start_timeout: Option<std::time::Duration>,
    /// Whether a target that already has tables keeps them, the copy then
    /// being held: a copy replayed on the app's own initiative must not
    /// replace what the pod wrote since the one that failed.
    pub spares_a_filled_target: bool,
    /// The project this member belongs to, which the progress events name.
    pub project_id: &'a str,
}

impl<'a> DataCopy<'a> {
    /// The copy a resolved pod's database needs at its switch, `None` when
    /// nothing can cross: a project with no database, a platform that runs
    /// no pod, or no native instance of the member's own major listening on
    /// the shared port, the rule of same version is what lets a logical
    /// copy cross (ADR 0025). The caller says so instead of copying.
    pub fn of_pod(
        pod: &'a ProjectPod,
        installed: &[ServiceVersion],
        direction: CopyDirection,
        backup_dir: &'a Path,
        platform: Platform,
    ) -> Option<Self> {
        let database = pod.database.as_ref()?;
        let member = DatabaseMember {
            slug: &pod.slug,
            volume_key: &pod.volume_key,
            engine: database.engine,
            major: catalog::image_major(&database.image.tag),
            port: database.port,
            database: &database.database,
            username: &database.username,
            password: &database.password,
            administrator_password: &database.administrator_password,
        };
        native_instance(
            installed,
            native_link::database_service_type(member.engine),
            member.major,
            member.port,
        )?;
        Some(Self {
            direction,
            member,
            gateway: platform.host_gateway()?,
            backup_dir,
            member_start_timeout: Some(pod.member_start_timeout(CopyMember::Database)),
            spares_a_filled_target: false,
            project_id: &pod.project_id,
        })
    }
}

/// What a return to the Native mode needs, read once so the copy can point
/// into it: the plan has already installed and rewritten, so this reads the
/// state that plan settled, the `.env`'s port, the machine's instances,
/// and never what preceded it.
pub struct NativeReturnCopy {
    /// Where the member reaches the host loopback, settled at the read: a
    /// platform with no measured gateway has no way to the other side.
    gateway: &'static str,
    slug: String,
    volume_key: String,
    engine: DatabaseEngine,
    major: String,
    port: u16,
    database: String,
    username: String,
    password: String,
    administrator_password: String,
    project_id: String,
}

impl NativeReturnCopy {
    /// `None` when nothing can cross: a project with no database, a pod
    /// that never deposited a database member, or no native instance of
    /// that member's own major on the port the `.env` names, the rule of
    /// same version, which the plan has already warned about (ADR 0025).
    pub fn read(
        inputs: &ProjectNativeInputs,
        reference_dir: &Path,
        platform: Platform,
    ) -> Result<Option<Self>> {
        let (Some(derived), Some(gateway)) =
            (inputs.derived.database.as_ref(), platform.host_gateway())
        else {
            return Ok(None);
        };
        let Some((engine, major)) = inputs.deposited_database.clone() else {
            return Ok(None);
        };
        if engine != derived.engine {
            return Ok(None);
        }
        if native_instance(
            &inputs.installed,
            native_link::database_service_type(engine),
            &major,
            derived.port,
        )
        .is_none()
        {
            return Ok(None);
        }
        // Read, never written: the administrator is bootstrapped with the
        // member's volume, so no file means no member ever ran, and a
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
            username: derived.username.clone(),
            password: derived.password.clone(),
            project_id: inputs.project_id.clone(),
        }))
    }

    /// The native instance this return reloads, by its service id.
    pub(super) fn target_instance(&self) -> String {
        ServiceVersion::make_id(native_link::database_service_type(self.engine), &self.major)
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
                username: &self.username,
                password: &self.password,
                administrator_password: &self.administrator_password,
            },
            gateway: self.gateway,
            backup_dir,
            member_start_timeout: None,
            spares_a_filled_target: false,
            project_id: &self.project_id,
        }
    }
}

/// The project's native instance of one member, when it is the one a copy
/// can cross to: the installed service of that member's own engine,
/// listening on the port both sides share, running the member's own major
/// (ADR 0025).
pub(super) fn native_instance<'a>(
    installed: &'a [ServiceVersion],
    service_type: ServiceType,
    major: &str,
    port: u16,
) -> Option<&'a ServiceVersion> {
    native_link::native_instance(installed, &[service_type], port)
        .filter(|instance| instance.major == major)
}

/// What a script does to the member, which is also the sentence a failure
/// carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Phase {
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
/// volume, so two projects, or one project's two majors, never collide.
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
    backup_file(copy.backup_dir, &volume, copy.direction)
}

/// The backup of the database member whose volume is `volume`.
fn backup_file(backup_dir: &Path, volume: &str, direction: CopyDirection) -> PathBuf {
    backup_dir.join(format!("{volume}.{}.sql.gz", direction.in_backup_name()))
}

/// The backups a copy into the pod may have left standing, one per member:
/// each says its member is still owed its data.
fn standing_backups(backup_dir: &Path, pod: &ProjectPod) -> Vec<PathBuf> {
    let direction = CopyDirection::ToContainer;
    pod.data_volumes()
        .into_iter()
        .map(|(member, volume)| match member {
            CopyMember::Database => backup_file(backup_dir, &volume, direction),
            CopyMember::Cache => cache_copy::backup_file(backup_dir, &pod.slug, direction),
        })
        .collect()
}

/// This database member's copy, as the shared frame runs it.
impl DataCopy<'_> {
    pub(super) fn member_copy(&self) -> MemberCopy<'_> {
        MemberCopy {
            direction: self.direction,
            container: catalog::project_database_container_name(self.member.slug),
            service: format!(
                "{}.service",
                catalog::project_database_container_name(self.member.slug)
            ),
            backup: backup_path(self),
            start_timeout: self.member_start_timeout,
            name: self.member.slug,
            project_id: self.project_id,
        }
    }
}

/// What one member's copy did once nothing refused it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Crossing {
    /// The target holds what the source held.
    Landed,
    /// The source answers and does not hold the project's database: the
    /// target keeps what it has, and nothing is owed to it.
    NothingToCopy,
    /// The target already has tables and the copy spares them: it was left
    /// untouched, and what it is owed stands until the developer settles it.
    Held,
}

/// Copies one project's database across its switch.
pub async fn copy_database(
    podman: &impl PodmanPort,
    copy: &DataCopy<'_>,
    emitter: &EventEmitter,
) -> Result<Crossing> {
    run_member_copy(
        podman,
        &copy.member_copy(),
        emitter,
        preflight(copy)?,
        |phase, backup| engine_script(copy, phase, backup),
    )
    .await
}

/// The read a database copy runs before its target is touched. Only the way
/// into the pod has one: the member it reads on the way back always holds
/// the project's database, and the native superuser that loads there is
/// refused nothing.
///
/// The native instance is shared, so it may answer without holding the
/// database of a project that never ran on it, which leaves nothing to copy
/// (issue #761). PostgreSQL is also asked for the extensions its load would
/// be refused; the mysql family loads as `root` over the member's own
/// socket.
fn preflight(copy: &DataCopy<'_>) -> Result<Option<Preflight>> {
    if copy.direction != CopyDirection::ToContainer {
        return Ok(None);
    }
    Ok(Some(match copy.member.engine {
        DatabaseEngine::MariaDb | DatabaseEngine::MySql => Preflight {
            script: mysql_database_probe(copy)?,
            unread: "the native instance could not be read, the target was left untouched",
            verdict: |_, _| Ok(()),
        },
        DatabaseEngine::PostgreSql => Preflight {
            script: postgres_extensions_probe(copy)?,
            unread: "the extensions of the native database could not be read, the target was \
                     left untouched",
            verdict: refuse_superuser_extensions,
        },
    }))
}

/// What a preflight exits with when the source answers and does not hold the
/// project's database: a code no database client and no other line of these
/// scripts exits with.
pub(super) const SOURCE_ABSENT: i32 = 40;

/// What a preflight exits with when the target already has tables the copy
/// must spare.
pub(super) const TARGET_FILLED: i32 = 41;

/// What a preflight exits with when the tables of the target could not be
/// counted, which says nothing of what a copy would replace.
pub(super) const TARGET_UNREAD: i32 = 42;

/// Ends a preflight on [`TARGET_FILLED`] when the target has a table.
/// `target_tables`, which each engine defines, prints how many it has.
const TARGET_EMPTINESS: &str = "wait_for target_ready
tables=$(target_tables) || exit 42
[ \"$tables\" = 0 ] || exit 41";

/// Ends a preflight on [`SOURCE_ABSENT`] when the project's database is not
/// on the source. `source_holds`, which each engine defines, prints a line
/// when it is, and one that fails ends the script on its own code, never
/// read as an absence.
const SOURCE_PRESENCE: &str = "held=$(source_holds)
[ -n \"$held\" ] || exit 40";

/// Refuses a copy whose source carries an extension the load could not
/// create, naming each one when every name can be shown.
fn refuse_superuser_extensions(copy: &MemberCopy<'_>, printed: &str) -> Result<()> {
    let Some(extensions) = superuser_extensions(printed) else {
        return Err(copy.failure(
            "the native database uses extensions the copy cannot bring into the pod and does not \
             name, a name it cannot show or one whose files are missing; drop them from the native \
             database, the target was left untouched",
        ));
    };
    if extensions.is_empty() {
        return Ok(());
    }
    Err(ServiceError::UntrustedPostgresExtensions {
        name: copy.name.to_string(),
        extensions,
    })
}

/// A read of the source a copy runs in the member before its first phase,
/// which may refuse the copy while the target is still intact. What the
/// script printed is handed to `verdict` alone; what it said on standard
/// error reaches neither the failure nor the logs.
pub(super) struct Preflight {
    script: Script,
    /// What a failure of the script itself leaves behind, the sentence the
    /// developer reads.
    unread: &'static str,
    verdict: fn(&MemberCopy<'_>, &str) -> Result<()>,
}

/// The script one phase runs, in the spelling the member's engine reads.
fn engine_script(copy: &DataCopy<'_>, phase: Phase, backup: Option<&str>) -> Result<Script> {
    match copy.member.engine {
        DatabaseEngine::MariaDb | DatabaseEngine::MySql => mysql_script(copy, phase, backup),
        DatabaseEngine::PostgreSql => postgres_script(copy, phase, backup),
    }
}

/// One member's copy as the frame runs it, whichever member carries the
/// data: where its clients run, which service the gesture may have to
/// start, and where the target's backup lives.
pub(super) struct MemberCopy<'a> {
    pub direction: CopyDirection,
    /// The member's container, which every client of this copy runs in.
    pub container: String,
    /// The member's own service, which the generator binds to its pod:
    /// starting it starts the pod, stopping it leaves the pod's other
    /// members alone.
    pub service: String,
    /// Where the target's backup lives for the length of the gesture.
    pub backup: PathBuf,
    /// How long the member may take to start, which bounds the wait of a
    /// copy into the container. `None` on the way back.
    pub start_timeout: Option<std::time::Duration>,
    /// The member's project, as a failure names it.
    pub name: &'a str,
    /// The project this member belongs to, which the progress events name.
    pub project_id: &'a str,
}

impl MemberCopy<'_> {
    /// Whether this copy still owes the project its data, as far as its
    /// backup says: the backup a failed gesture could not consume is what
    /// says so, and a landed copy sets it aside. A gesture that failed before
    /// any backup is remembered by the member's copy-due token instead,
    /// which the gesture reads beside this (issue #205).
    ///
    /// The project's mode cannot answer this. A copy into the container
    /// fails with the project ALREADY in that mode, every refusal is
    /// behind the mode write by the time a member exists to copy into
    /// (review of PR #63), so the retry ADR 0025 promises would otherwise
    /// find nothing left to do.
    pub(super) fn is_due(&self) -> bool {
        self.backup.exists()
    }

    fn failure(&self, detail: &str) -> ServiceError {
        ServiceError::DataCopyFailed {
            name: self.name.to_string(),
            detail: detail.to_string(),
        }
    }
}

/// Which end of the copy a client addresses. The target of a switch INTO
/// the container is the member, and so is the source of a switch back out
/// of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Side {
    /// The side being read, and never written.
    Source,
    /// The side being saved, emptied and reloaded.
    Target,
}

impl Side {
    pub(super) fn is_the_member(self, direction: CopyDirection) -> bool {
        matches!(
            (direction, self),
            (CopyDirection::ToContainer, Self::Target) | (CopyDirection::ToNative, Self::Source)
        )
    }
}

/// Everything a copy's scripts read of the member, as variables: its port,
/// its database, and the address of the host gateway, `DB_PORT`,
/// `DB_DATABASE` and `GATEWAY`, then the login of the native instance,
/// `NATIVE_ADMIN`, and the dump's receipt, `RECEIPT`.
fn copy_variables(copy: &DataCopy<'_>) -> Result<Script> {
    let mut script = Script::new();
    script
        .var("DB_PORT", copy.member.port.to_string())?
        .var("DB_DATABASE", copy.member.database)?
        .var("GATEWAY", copy.gateway)?
        .var("NATIVE_ADMIN", NATIVE_ADMINISTRATOR)?
        .var("RECEIPT", DUMP_RECEIPT)?;
    Ok(script)
}

/// Waits for one side to answer before touching it, a minute at most,
/// exiting 10 when it never does: a member this gesture has just started,
/// or a native instance the plan has just installed, both accept a socket
/// well before they serve. `wait_for target_ready` names the probe, a shell
/// function each script defines, and every probe used here answers on
/// reachability alone, so none needs a credential of its own.
pub(super) const WAIT_FOR: &str = "wait_for() {
  i=0
  until \"$1\" >/dev/null 2>&1; do i=$((i+1)); [ \"$i\" -lt 60 ] || exit 10; sleep 1; done
}";

/// Which shell function addresses each side, by direction: the target of a
/// switch INTO the container is the member, and so is the source of a
/// switch back out of it. `target_side` and `source_side` run their
/// arguments against one side, `target_ready` and `source_ready` probe it.
pub(super) fn sides(direction: CopyDirection) -> &'static str {
    match direction {
        CopyDirection::ToContainer => {
            "target_side() { member_side \"$@\"; }
source_side() { native_side \"$@\"; }
target_ready() { member_ready; }
source_ready() { native_ready; }"
        }
        CopyDirection::ToNative => {
            "target_side() { native_side \"$@\"; }
source_side() { member_side \"$@\"; }
target_ready() { native_ready; }
source_ready() { member_ready; }"
        }
    }
}

/// A dump whose own failure would otherwise be swallowed: a POSIX shell has
/// no `pipefail`, and a truncated stream loads without complaint.
pub(super) const DUMP_RECEIPT: &str = "/tmp/fadogen-dump.rc";

/// The backup travels on standard output, and the host decodes what comes
/// back whole. Everything else a backup phase runs writes there too, psql
/// acknowledges on standard output every statement it is handed, and those
/// words, glued in front of the base64, shift its padding off a multiple of
/// four, so the encoder is given a channel of its own and standard output
/// goes to standard error. Nothing is silenced by that: a client still says
/// what it was handed, next to the errors it raises anyway.
pub(super) const BACKUP_CHANNEL: &str = "exec 3>&1 1>&2";

/// The target's dump, gzipped and base64-encoded on the channel opened by
/// [`BACKUP_CHANNEL`], which carries nothing else, its failure written to
/// the receipt.
const BACKUP_TARGET: &str = "rm -f \"$RECEIPT\"
{ target_dump || echo failed > \"$RECEIPT\"; } | gzip | base64 >&3
[ ! -s \"$RECEIPT\" ] || exit 21";

/// The source's dump piped into the target's loading client,
/// `target_load`, its receipt checked the same way.
const LOAD_FROM_SOURCE: &str = "rm -f \"$RECEIPT\"
{ source_dump || echo failed > \"$RECEIPT\"; } | target_load
[ ! -s \"$RECEIPT\" ] || exit 21";

/// The backup this gesture took, `BACKUP`, decoded into the target's
/// loading client. The host already refused anything outside the base64
/// alphabet in [`execution::decode_base64`].
const RESTORE_BACKUP: &str = "printf '%s\\n' \"$BACKUP\" | base64 -d | gzip -d | target_load";

/// Declares the backup a restore reads, `BACKUP`, when the phase has one.
fn backup_variable(script: &mut Script, backup: Option<&str>) -> Result<()> {
    if let Some(backup) = backup {
        script.var("BACKUP", backup)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;

/// The copy against the real pinned images, one container playing the pod's
/// member and another playing the native instance. Run only on an ephemeral
/// CI host: it starts servers, and the production transport remains
/// [`PodmanPort`].
#[cfg(test)]
mod image_tests;
