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
//! ever read. A copy that fails reloads the target from that backup.

use std::path::{Path, PathBuf};

use sqlx::SqlitePool;

use crate::domain::services::datastore::model::{ServiceType, ServiceVersion};
use crate::domain::services::datastore::repository as datastore_repo;
use crate::domain::services::error::{Result, ServiceError};
use crate::domain::services::mode::cache_copy::{CacheCopy, NativeReturnCache, copy_cache};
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
            member_start_timeout: None,
            project_id: &self.project_id,
        }
    }
}

/// Copies a project's data into its members at the gesture that brings it
/// into the Container mode (ADR 0025), and at the retry of a gesture whose
/// copy could not land.
///
/// `entering` is that first condition: a redeposit, or a switch-on of a
/// project already in that mode, must never overwrite the volumes the
/// members have been writing to. A copy is due when the gesture enters,
/// when the member's copy-due token stands, or when its backup does. A
/// project with nothing that can cross, no member, cache keys with no
/// prefix of their own, or no native instance of a member's own engine and
/// major on the shared port, switches without a copy, and says so.
pub async fn copy_into_member(
    handles: &ModeHandles<'_, impl PodmanPort>,
    pod: &ProjectPod,
    unit_paths: &UnitPaths,
    entering: bool,
) -> Result<()> {
    let installed = datastore_repo::get_all_services(handles.pool)
        .await
        .map_err(|e| ServiceError::InvalidInput(e.to_string()))?;
    let backups = &unit_paths.data_backup_dir;
    let database = DataCopy::of_pod(
        pod,
        &installed,
        CopyDirection::ToContainer,
        backups,
        handles.platform,
    );
    let cache = CacheCopy::of_pod(
        pod,
        &installed,
        CopyDirection::ToContainer,
        backups,
        handles.platform,
    );
    // The token a failed entry left is what says a member is still owed
    // its data, where no backup was ever taken (issue #205). Read per
    // member: a member whose copy landed has been written to since, and the
    // retry the other one is owed must not copy over it.
    let reference_dir = &unit_paths.reference_dir;
    // A volume recreated since its copy landed, a Machine removed and
    // created again, is owed its data like a member never filled
    // (issue #360).
    copy_witness::mark_lost_copies(handles.podman, reference_dir, &pod.slug, &pod.volume_key)
        .await?;
    let owed = copy_due::of_project(reference_dir, &pod.slug, &pod.volume_key)?;
    let mut project = ProjectCopy::default();
    let database_due = database
        .as_ref()
        .filter(|copy| entering || owed.database || copy.member_copy().is_due());
    let cache_due = cache
        .as_ref()
        .filter(|copy| entering || owed.cache || copy.member_copy().is_due());
    // The volume each copy is about to land in is witnessed BEFORE the
    // copy, so a later return can tell it from a volume recreated empty.
    // Witnessed after, a witness that could not be written would leave a
    // landed copy, its token consumed, with nothing that ever retries it.
    // Before, a witness that cannot be written refuses the copies: their
    // tokens stand and the next gesture tries both again. A copy that then
    // fails leaves its token, which still says the member is owed.
    let witnessed: Vec<(CopyMember, String)> = pod
        .data_volumes()
        .into_iter()
        .filter(|(member, _)| match member {
            CopyMember::Database => database_due.is_some(),
            CopyMember::Cache => cache_due.is_some(),
        })
        .collect();
    let witness = copy_witness::record(
        handles.podman,
        reference_dir,
        &pod.slug,
        &pod.volume_key,
        &witnessed,
    )
    .await;
    let witness_written = witness.is_ok();
    if let Err(e) = witness {
        project.record(Err(e));
    }
    let database_settled = match database_due {
        Some(_) if !witness_written => false,
        Some(copy) => {
            let outcome = copy_database(handles.podman, copy, handles.emitter).await;
            let copied = outcome.is_ok();
            project.record(outcome);
            copied
        }
        // Nothing of this member can cross, or nothing is owed to it.
        None => true,
    };
    let cache_settled = match cache_due {
        Some(_) if !witness_written => false,
        Some(copy) => {
            let outcome = copy_cache(handles.podman, copy, handles.emitter).await;
            let copied = outcome.is_ok();
            project.record(outcome);
            copied
        }
        None => true,
    };
    // A token is consumed once its member's copy has landed, or once it is
    // settled that nothing of that member crosses. One that cannot be
    // consumed surfaces: left standing, it would make the next gesture copy
    // the native data over what the member has written since.
    for (member, settled) in [
        (CopyMember::Database, database_settled),
        (CopyMember::Cache, cache_settled),
    ] {
        if settled
            && let Err(e) = copy_due::clear(reference_dir, &pod.slug, &pod.volume_key, member)
        {
            project.record(Err(ServiceError::InitFailed(format!(
                "the copy-due token of {} could not be consumed: {e}",
                pod.slug
            ))));
        }
    }
    project.close(handles.emitter, &pod.project_id, &pod.slug, entering)
}

/// Copies a project's data back out of its pod, on the state the native
/// switch plan has just settled: the `.env` it rewrote and the instances it
/// installed, never what preceded them (ADR 0025).
///
/// A member with nothing that can cross comes back without a copy, which
/// the plan already announced and which this says again. A copy that fails
/// refuses the switch while the project still runs in its pod.
pub async fn copy_back_to_native(
    podman: &impl PodmanPort,
    pool: &SqlitePool,
    unit_paths: &UnitPaths,
    project_id: &str,
    emitter: &EventEmitter,
    platform: Platform,
) -> Result<()> {
    let mut inputs =
        projects::native_plan_inputs(pool, &unit_paths.reference_dir, project_id).await?;
    // A member whose volume was recreated since its copy landed holds none
    // of the project's data: it is owed its data again, and the native
    // instance stays the only truth (issue #360).
    if copy_witness::mark_lost_copies(
        podman,
        &unit_paths.reference_dir,
        &inputs.slug,
        &inputs.volume_key,
    )
    .await?
    {
        inputs.copy_due =
            copy_due::of_project(&unit_paths.reference_dir, &inputs.slug, &inputs.volume_key)?;
    }
    let backups = &unit_paths.data_backup_dir;
    let database = NativeReturnCopy::read(&inputs, &unit_paths.reference_dir, platform)?;
    let cache = NativeReturnCache::read(&inputs, platform);
    let mut project = ProjectCopy::default();
    // A member whose copy-due token stands was never filled: the native
    // instance is still the only truth of its data, and copying the member
    // back would destroy it. It comes back without a copy, which the plan
    // announced, and the switch consumes the token once the project is
    // native (ADR 0025).
    for member in CopyMember::ALL {
        if inputs.copy_due.of(member) {
            log::info!(
                "[Mode] {member:?} member of {} never received its data, it comes back without a copy",
                inputs.slug
            );
        }
    }
    if let Some(read) = database.as_ref().filter(|_| !inputs.copy_due.database) {
        project.record(copy_database(podman, &read.copy(backups), emitter).await);
    }
    if let Some(read) = cache.as_ref().filter(|_| !inputs.copy_due.cache) {
        project.record(copy_cache(podman, &read.copy(backups), emitter).await);
    }
    project.close(emitter, project_id, &inputs.slug, true)
}

/// What became of a project's members at one switch. A project has two of
/// them and one gesture: the page listens for exactly one closing event,
/// and what the developer needs to know is whether any of their data
/// crossed.
#[derive(Default)]
struct ProjectCopy {
    copied: bool,
    failure: Option<ServiceError>,
}

impl ProjectCopy {
    fn record(&mut self, outcome: Result<()>) {
        match outcome {
            Ok(()) => self.copied = true,
            // The first failure is the one that surfaces, exactly as the
            // gesture around it keeps its own: a member that could not
            // cross does not stop the other from trying.
            Err(failure) => {
                self.failure.get_or_insert(failure);
            }
        }
    }

    /// Closes the gesture with one outcome. `switching` is whether this
    /// gesture is the one that carries the project across: a redeposit
    /// that had nothing to copy says nothing, where a project entering the
    /// Container mode, or coming back from it, is told its data stayed
    /// where it was.
    fn close(
        self,
        emitter: &EventEmitter,
        project_id: &str,
        slug: &str,
        switching: bool,
    ) -> Result<()> {
        let outcome = match (&self.failure, self.copied) {
            (Some(_), _) => typed_events::DataCopyOutcome::Failed,
            (None, true) => typed_events::DataCopyOutcome::Copied,
            (None, false) => {
                if !switching {
                    return Ok(());
                }
                log::info!("[Mode] Project {slug} switched without a data copy");
                typed_events::DataCopyOutcome::Skipped
            }
        };
        emitter.emit_serialized(
            events::MODE_DATA_COPY_COMPLETE,
            &typed_events::DataCopyComplete {
                project_id: project_id.to_string(),
                outcome,
            },
        );
        match self.failure {
            Some(failure) => Err(failure),
            None => Ok(()),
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
    copy.backup_dir.join(format!(
        "{volume}.{}.sql.gz",
        copy.direction.in_backup_name()
    ))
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

/// Copies one project's database across its switch.
pub async fn copy_database(
    podman: &impl PodmanPort,
    copy: &DataCopy<'_>,
    emitter: &EventEmitter,
) -> Result<()> {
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
/// into the pod has one, and only for PostgreSQL: the way back loads as the
/// native superuser, and the mysql family loads as `root` over the member's
/// own socket, so neither is refused an extension.
fn preflight(copy: &DataCopy<'_>) -> Result<Option<Preflight>> {
    if copy.direction != CopyDirection::ToContainer
        || copy.member.engine != DatabaseEngine::PostgreSql
    {
        return Ok(None);
    }
    Ok(Some(Preflight {
        script: postgres_extensions_probe(copy)?,
        unread: "the extensions of the native database could not be read, the target was left \
                 untouched",
        verdict: refuse_superuser_extensions,
    }))
}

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
    /// says so, and a landed copy removes it. A gesture that failed before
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

/// Runs one member's copy: the target is saved first, then emptied and
/// reloaded from the source, and a load that fails puts the backup back
/// (ADR 0025). A preflight, when the copy has one, runs before all of that
/// and may refuse the copy with the target untouched. The gesture around it
/// is what closes the project's copy.
pub(super) async fn run_member_copy(
    podman: &impl PodmanPort,
    copy: &MemberCopy<'_>,
    emitter: &EventEmitter,
    preflight: Option<Preflight>,
    script: impl Fn(Phase, Option<&str>) -> Result<Script>,
) -> Result<()> {
    // On the way back the member is the SOURCE, and a project whose pod is
    // switched off still carries its data out of it: the member runs for
    // the length of the copy and no longer, so a switch this copy refuses
    // leaves the pod exactly as it was (ADR 0025). That `start` blocks
    // until the member runs, so no phase can precede it.
    //
    // The other direction starts nothing, and nothing before it proves the
    // member runs: the gesture drove the pod's service alone, its members
    // start behind it, and the identity reconciliation reads the member
    // only when its receipt is stale. The copy therefore waits for the
    // member itself, within the start timeout its Unit writes, and runs no
    // phase in a member that did not settle active (issue #204). What the
    // wait proves is that `exec` reaches a running container; the server
    // inside it is each script's own `ready_loop` to wait for.
    //
    // A preflight runs in the member too, so after the wait, and before the
    // first phase, so a copy it refuses has touched nothing.
    let started = match copy.direction {
        CopyDirection::ToNative => start_member_if_stopped(podman, copy).await,
        CopyDirection::ToContainer => wait_for_member(podman, copy).await.map(|()| false),
    };
    match started {
        Ok(started) => {
            let outcome = match &preflight {
                Some(preflight) => run_preflight(podman, copy, preflight).await,
                None => Ok(()),
            };
            let outcome = match outcome {
                Ok(()) => run_copy(podman, copy, emitter, &script).await,
                refused => refused,
            };
            if started {
                stop_member(podman, copy).await;
            }
            outcome
        }
        Err(failure) => Err(failure),
    }
}

/// Runs a preflight in the member and hands what it printed to its verdict.
async fn run_preflight(
    podman: &impl PodmanPort,
    copy: &MemberCopy<'_>,
    preflight: &Preflight,
) -> Result<()> {
    let output = podman
        .exec_script(&shell_quote(&copy.container), &preflight.script)
        .await
        .map_err(|_| copy.failure("the member could not be reached"))?;
    if !output.success() {
        return Err(copy.failure(preflight.unread));
    }
    (preflight.verdict)(copy, &output.stdout)
}

/// Waits for the member a copy into the container runs in, which nothing
/// else is known to have read.
async fn wait_for_member(podman: &impl PodmanPort, copy: &MemberCopy<'_>) -> Result<()> {
    // Only the way back is built without a bound. A copy into the container
    // that carries none is refused rather than left to wait for nothing.
    let Some(bound) = copy.start_timeout else {
        return Err(copy.failure("the copy was given no bound to wait for its member within"));
    };
    match member_wait::settled(podman, &copy.service, bound).await {
        Ok(Settled::Active) => Ok(()),
        Ok(Settled::Inactive) => Err(copy.failure("the member is not running")),
        Ok(Settled::Failed) => Err(copy.failure("the member failed to start")),
        Err(Unsettled::Unobserved) => {
            Err(copy.failure("the member's activity could not be observed"))
        }
        Err(Unsettled::TimedOut(bound)) => {
            Err(copy.failure(&Unsettled::still_activating("the member", bound)))
        }
        Err(Unsettled::Indeterminate) => {
            Err(copy.failure("the member's activity is indeterminate"))
        }
    }
}

/// Starts the member when it is not already running, answering whether
/// this gesture is the one that started it.
async fn start_member_if_stopped(podman: &impl PodmanPort, copy: &MemberCopy<'_>) -> Result<bool> {
    let output = podman
        .systemctl_user(&["is-active", &copy.service])
        .await
        .map_err(|_| copy.failure("the member's activity could not be observed"))?;
    if output.stdout.trim() == "active" && output.success() {
        return Ok(false);
    }
    podman
        .systemctl_user(&["start", &copy.service])
        .await
        .map_err(|_| copy.failure("the member could not be started for the copy"))
        .and_then(|output| {
            if output.success() {
                Ok(true)
            } else {
                Err(copy.failure("the member could not be started for the copy"))
            }
        })
}

/// Puts the member back where the copy found it. A stop that does not land
/// never fails the copy: the data crossed, and the switch that follows
/// stops the pod anyway.
async fn stop_member(podman: &impl PodmanPort, copy: &MemberCopy<'_>) {
    match podman.systemctl_user(&["stop", &copy.service]).await {
        Ok(output) if output.success() => {}
        outcome => log::warn!(
            "[Mode] Member of {} not stopped after its copy: {outcome:?}",
            copy.name
        ),
    }
}

async fn run_copy(
    podman: &impl PodmanPort,
    copy: &MemberCopy<'_>,
    emitter: &EventEmitter,
    script: &impl Fn(Phase, Option<&str>) -> Result<Script>,
) -> Result<()> {
    let encoded = run(podman, copy, emitter, script, Phase::Backup, None).await?;
    write_backup(&copy.backup, &encoded)?;
    let outcome = run(podman, copy, emitter, script, Phase::Load, None)
        .await
        .map(|_| ());
    if outcome.is_ok() {
        // The data the copy replaced still lives on the source side, which
        // was only read: keeping the file would pile up a dump per project
        // and per gesture for nothing.
        remove_backup(&copy.backup);
        return outcome;
    }
    run(
        podman,
        copy,
        emitter,
        script,
        Phase::Restore,
        Some(&encoded),
    )
    .await?;
    outcome
}

/// Runs one phase's script in the member, with everything it says on
/// standard input: a credential on a command line would be readable in the
/// Machine's process list.
async fn run(
    podman: &impl PodmanPort,
    copy: &MemberCopy<'_>,
    emitter: &EventEmitter,
    script: &impl Fn(Phase, Option<&str>) -> Result<Script>,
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
    let script = script(phase, backup)?;
    let output = podman
        .exec_script(&shell_quote(&copy.container), &script)
        .await
        .map_err(|_| copy.failure("the member could not be reached"))?;
    if !output.success() {
        return Err(copy.failure(&phase.detail(&copy.backup)));
    }
    Ok(output.stdout)
}

/// The backup travels base64-encoded, the transport reads standard output
/// as text, and is stored as the gzip stream it wraps.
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
/// alphabet in [`decode_base64`].
const RESTORE_BACKUP: &str = "printf '%s\\n' \"$BACKUP\" | base64 -d | gzip -d | target_load";

/// Declares the backup a restore reads, `BACKUP`, when the phase has one.
fn backup_variable(script: &mut Script, backup: Option<&str>) -> Result<()> {
    if let Some(backup) = backup {
        script.var("BACKUP", backup)?;
    }
    Ok(())
}

/// One phase of the mysql family. Every SQL payload is a variable, handed
/// whole to the client by `printf`: the database name comes from the
/// project's `.env`, which the developer does not always write themselves,
/// and the member reaches the shared native instance as a passwordless
/// superuser, so a name read as code would reach every other project's
/// data.
fn mysql_script(copy: &DataCopy<'_>, phase: Phase, backup: Option<&str>) -> Result<Script> {
    let engine = copy.member.engine;
    let quoted = mysql_identifier(copy.member.database);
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
                .line("wait_for source_ready")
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
/// under the role that side gives its objects to, `TARGET_OWNER`.
/// `ON_ERROR_STOP` is to psql what the receipt file is to the pipe: without
/// it a dump that breaks loads halfway and psql still exits zero. The load
/// is one transaction, so a target it cannot fill stays empty rather than
/// half full. The session role costs the member's load its superuser: a
/// dump creating an extension only a superuser can create,
/// `pg_stat_statements` and the rest of contrib's untrusted ones, would fail
/// here where the way back loads as a superuser and passes (#169). The probe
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
target_load() { target_side env PGOPTIONS=\"-c role=$TARGET_OWNER\" PGDATABASE=\"$DB_DATABASE\" psql -X --no-password -v ON_ERROR_STOP=1 --single-transaction; }
target_dump() { target_side env PGDATABASE=\"$DB_DATABASE\" pg_dump --no-password --no-owner --no-privileges; }
source_dump() { source_side env PGDATABASE=\"$DB_DATABASE\" pg_dump --no-password --no-owner --no-privileges; }";

/// The role the copy leaves the objects it loads to on one side. In the pod
/// that is the role every application login starts its sessions as, so the
/// project's own login can migrate what the copy brought in; natively it is
/// the superuser, which is also the login a project's `.env` names there.
/// Neither side knows the other's roles, which is why the dump carries no
/// owner at all.
fn postgres_owner(copy: &DataCopy<'_>, side: Side) -> &'static str {
    if side.is_the_member(copy.direction) {
        database::POSTGRES_OWNER
    } else {
        NATIVE_ADMINISTRATOR
    }
}

/// The variables and functions every PostgreSQL script of a copy starts
/// with.
fn postgres_frame(copy: &DataCopy<'_>) -> Result<Script> {
    let mut script = copy_variables(copy)?;
    script
        .var("PG_ADMIN", database::POSTGRES_ADMIN)?
        .var("TARGET_OWNER", postgres_owner(copy, Side::Target))?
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
const POSTGRES_SQL_PREAMBLE: &str =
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

fn postgres_script(copy: &DataCopy<'_>, phase: Phase, backup: Option<&str>) -> Result<Script> {
    let database = copy.member.database;
    let owner = postgres_owner(copy, Side::Target);
    let mut script = postgres_frame(copy)?;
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
                .line("wait_for source_ready")
                .line("printf '%s' \"$EMPTY_SQL\" | target_admin")
                .line(LOAD_FROM_SOURCE);
        }
        // A plain dump names no database of its own, so the target is built
        // again before the backup goes back in.
        Phase::Restore => {
            script.var("EMPTY_SQL", postgres_empty(database, owner))?;
            backup_variable(&mut script, backup)?;
            script
                .line("wait_for target_ready")
                .line("printf '%s' \"$EMPTY_SQL\" | target_admin")
                .line(RESTORE_BACKUP);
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

/// The probe a copy into the container runs before it saves the target: the
/// source names the extensions the load would be refused, and a copy that
/// could not land is refused while the target is still intact (issue #309).
/// It reads the source's catalog in the project's own database, where its
/// extensions live; `-q` keeps the preamble's command tags off standard
/// output, `-At` leaves one bare name per line.
fn postgres_extensions_probe(copy: &DataCopy<'_>) -> Result<Script> {
    let mut script = postgres_frame(copy)?;
    script
        .var(
            "EXTENSIONS_SQL",
            format!("{POSTGRES_SQL_PREAMBLE}{POSTGRES_SUPERUSER_EXTENSIONS}"),
        )?
        .line(
            "source_catalog() { source_side env PGDATABASE=\"$DB_DATABASE\" psql -X --no-password -q -At -v ON_ERROR_STOP=1; }",
        )
        .line("wait_for source_ready")
        .line("printf '%s' \"$EXTENSIONS_SQL\" | source_catalog");
    Ok(script)
}

/// The names the probe printed, `None` when a line is not shaped like an
/// extension name. Each line is a catalog name and carries nothing of the
/// project, but only one of that shape is ever shown, so nothing else a
/// client could print reaches an error. Any other line, the query's `?` or
/// a blank one it never prints for a row, is still an extension the load
/// would be refused, so it is never read as no extension at all.
fn superuser_extensions(printed: &str) -> Option<Vec<String>> {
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

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::domain::units::catalog::DatabaseEngine;
    use crate::infra::podman::{
        CommandOutput,
        fake::{PodmanCall, ScriptedPodman},
    };

    /// The start timeout a project member's Unit writes, as a copy into the
    /// container is handed it.
    const MEMBER_START_TIMEOUT: Option<std::time::Duration> =
        Some(std::time::Duration::from_secs(90));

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

    #[cfg(unix)]
    fn mysql_member() -> DatabaseMember<'static> {
        DatabaseMember {
            engine: DatabaseEngine::MySql,
            major: "9",
            ..member()
        }
    }

    /// The member of one engine, on the port and the major its own family
    /// takes.
    #[cfg(unix)]
    fn member_of(engine: DatabaseEngine) -> DatabaseMember<'static> {
        match engine {
            DatabaseEngine::MariaDb => member(),
            DatabaseEngine::MySql => mysql_member(),
            DatabaseEngine::PostgreSql => postgres_member(),
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_mysql_dump_leaves_the_source_servers_own_transaction_history_behind() {
        // MySQL runs with GTIDs on out of the box, and its dump replays the
        // source's `GTID_PURGED` on the target: two independent servers,
        // each with a history of its own, and the target refuses the
        // identifiers it has already executed. MariaDB writes none and its
        // dump does not know the option.
        let dir = tempfile::tempdir().unwrap();
        for member in [member(), mysql_member()] {
            let copy = DataCopy {
                direction: CopyDirection::ToContainer,
                member,
                gateway: "host.containers.internal",
                backup_dir: dir.path(),
                member_start_timeout: MEMBER_START_TIMEOUT,
                project_id: "ab123456",
            };
            let program = MysqlClient::Dump.binary(copy.member.engine);
            // The backup dumps the target, the load the source.
            for phase in [Phase::Backup, Phase::Load] {
                let dumps = calls_to(&copy, phase, program).await;
                assert_eq!(dumps.len(), 1, "{phase:?}: {dumps:?}");
                // Both separators are pinned: spliced without its own
                // space the flag would glue to the option before it, and
                // the dump would refuse the whole line.
                assert_eq!(
                    dumps[0].ends_with(" --set-gtid-purged=OFF --databases app"),
                    copy.member.engine == DatabaseEngine::MySql,
                    "only mysqldump is told to leave them out: {dumps:?}"
                );
            }
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn each_engine_of_the_mysql_family_is_addressed_by_its_own_binaries() {
        // MariaDB renamed all three of its clients and MySQL kept the
        // original names; neither image carries the other's, so every line
        // the copy writes is spelled for the engine its member runs, the
        // way the identity reconciliation already spells its own.
        let dir = tempfile::tempdir().unwrap();
        for (member, shell, dump, admin) in [
            (member(), "mariadb", "mariadb-dump", "mariadb-admin"),
            (mysql_member(), "mysql", "mysqldump", "mysqladmin"),
        ] {
            let copy = DataCopy {
                direction: CopyDirection::ToContainer,
                member,
                gateway: "host.containers.internal",
                backup_dir: dir.path(),
                member_start_timeout: MEMBER_START_TIMEOUT,
                project_id: "ab123456",
            };
            // The load reaches both sides: each is probed, the target is
            // handed its SQL and the source is read.
            let engine = copy.member.engine;
            let probes = calls_to(&copy, Phase::Load, admin).await;
            assert_eq!(probes.len(), 2, "{engine:?} probes both sides by {admin}");
            assert!(probes.iter().all(|call| call.ends_with(" ping")));
            assert!(
                !calls_to(&copy, Phase::Load, shell).await.is_empty(),
                "{engine:?} is handed its SQL by {shell}"
            );
            assert_eq!(
                calls_to(&copy, Phase::Load, dump).await.len(),
                1,
                "{engine:?} is read by {dump}"
            );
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

    /// A fake whose member answers `active` to the read a copy into the
    /// container starts with.
    fn member_running() -> ScriptedPodman {
        ScriptedPodman::new().ssh_output(output(0, "active\n"))
    }

    fn into_the_container(dir: &Path) -> DataCopy<'_> {
        DataCopy {
            direction: CopyDirection::ToContainer,
            member: member(),
            gateway: "host.containers.internal",
            backup_dir: dir,
            member_start_timeout: MEMBER_START_TIMEOUT,
            project_id: "ab123456",
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_copy_into_the_container_waits_for_a_member_still_activating() {
        // Nobody has read the member when the receipt of its identity is
        // current: the gesture started the pod's service alone, and an
        // `exec` in a member that does not run yet fails the save in well
        // under a second (issue #204).
        let dir = tempfile::tempdir().unwrap();
        let podman = ScriptedPodman::new()
            .ssh_output(output(3, "activating\n"))
            .ssh_output(output(0, "active\n"))
            .ssh_output(output(0, "H4sIAAAAAAAAA+3BMQ==\n"))
            .ssh_output(output(0, ""));

        copy_database(&podman, &into_the_container(dir.path()), &silent_emitter())
            .await
            .expect("the copy waits, then passes");

        let calls = podman.calls();
        assert_eq!(calls.len(), 4);
        for read in &calls[..2] {
            assert_eq!(
                read,
                &PodmanCall::ssh(&["systemctl", "--user", "is-active", "fadogen-app-db.service"])
            );
        }
        assert!(script(&calls[2]).contains("mariadb-dump"));
    }

    #[tokio::test(start_paused = true)]
    async fn a_copy_into_the_container_never_runs_in_a_member_that_did_not_settle_active() {
        let dir = tempfile::tempdir().unwrap();
        for (answers, detail) in [
            (
                vec![output(3, "activating\n"), output(3, "failed\n")],
                "the member failed to start",
            ),
            (vec![output(3, "inactive\n")], "the member is not running"),
            (
                vec![output(3, "activating\n"); 90 * 4 + 1],
                "the member was still activating after 90 s",
            ),
            (
                vec![output(3, "deactivating\n")],
                "the member's activity is indeterminate",
            ),
        ] {
            let mut podman = ScriptedPodman::new();
            let reads = answers.len();
            for answer in answers {
                podman = podman.ssh_output(answer);
            }
            let failure =
                copy_database(&podman, &into_the_container(dir.path()), &silent_emitter())
                    .await
                    .expect_err("no phase runs");
            let ServiceError::DataCopyFailed { detail: said, .. } = failure else {
                panic!("{failure}");
            };
            assert_eq!(said, detail);
            assert_eq!(podman.calls().len(), reads, "no exec followed the reads");
        }
    }

    #[tokio::test]
    async fn a_copy_into_the_container_built_without_a_bound_is_refused() {
        // Nothing scripted: a read or a phase would panic on its first call.
        let dir = tempfile::tempdir().unwrap();
        let podman = ScriptedPodman::new();
        let copy = DataCopy {
            member_start_timeout: None,
            ..into_the_container(dir.path())
        };
        let failure = copy_database(&podman, &copy, &silent_emitter())
            .await
            .expect_err("the copy is refused");
        assert!(failure.to_string().contains("no bound"), "{failure}");
        assert!(podman.calls().is_empty());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_copy_into_the_container_saves_the_member_before_loading_the_native_data() {
        // The target is dumped under the app's data directory first, then
        // emptied and reloaded from the source, which is only ever read
        // (ADR 0025). A successful copy keeps no backup: the data it
        // replaced still lives on the source side.
        let dir = tempfile::tempdir().unwrap();
        let podman = member_running()
            .ssh_output(output(0, "H4sIAAAAAAAAA+3BMQ==\n"))
            .ssh_output(output(0, ""));

        copy_database(
            &podman,
            &DataCopy {
                direction: CopyDirection::ToContainer,
                member: member(),
                gateway: "host.containers.internal",
                backup_dir: dir.path(),
                member_start_timeout: MEMBER_START_TIMEOUT,
                project_id: "ab123456",
            },
            &silent_emitter(),
        )
        .await
        .expect("the copy succeeds");

        // The read of the member comes first, the phases follow it.
        let calls = &podman.calls()[1..];
        assert_eq!(calls.len(), 2);
        // The backup reads the target, the member, over its own socket,
        // the only way its root account is reachable.
        let (_, backup) = replayed(&script(&calls[0])).await;
        let dumped = named(backup, "mariadb-dump");
        assert_eq!(dumped.len(), 1, "{dumped:?}");
        assert!(dumped[0].starts_with("MYSQL_PWD=admin-secret mariadb-dump --protocol=socket"));
        assert!(!dumped[0].contains("host.containers.internal"));
        // The load empties the target and reads the source through the host
        // gateway, both clients running inside the member.
        let (handed, load) = replayed(&script(&calls[1])).await;
        assert_eq!(
            handed.matches("DROP DATABASE IF EXISTS `app`").count(),
            1,
            "the source side is only ever read: {handed}"
        );
        let read = named(load, "mariadb-dump");
        assert!(
            read[0].starts_with("mariadb-dump --protocol=tcp -h host.containers.internal -P3306"),
            "{read:?}"
        );
        assert!(
            std::fs::read_dir(dir.path()).is_ok_and(|mut entries| entries.next().is_none()),
            "a successful copy leaves no backup behind"
        );
    }

    fn postgres_member() -> DatabaseMember<'static> {
        DatabaseMember {
            engine: DatabaseEngine::PostgreSql,
            major: "17",
            port: 5432,
            ..member()
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_postgresql_copy_runs_every_client_in_the_member() {
        // The same frame as MariaDB, with the clients PostgreSQL ships: the
        // target is dumped first, then emptied and reloaded from the
        // source, which is only ever read (ADR 0025). The member answers on
        // its own socket, where the trust rule of its HBA file stands, and
        // the native instance is joined through the host gateway.
        let dir = tempfile::tempdir().unwrap();
        let podman = member_running()
            .ssh_output(output(0, "")) // the source carries no superuser extension
            .ssh_output(output(0, "H4sIAAAAAAAAA+3BMQ==\n"))
            .ssh_output(output(0, ""));

        copy_database(
            &podman,
            &DataCopy {
                direction: CopyDirection::ToContainer,
                member: postgres_member(),
                gateway: "host.containers.internal",
                backup_dir: dir.path(),
                member_start_timeout: MEMBER_START_TIMEOUT,
                project_id: "ab123456",
            },
            &silent_emitter(),
        )
        .await
        .expect("the copy succeeds");

        // The read of the member and the probe of the source come first,
        // the phases follow them.
        let calls = &podman.calls()[2..];
        assert_eq!(calls.len(), 2);
        let (_, backup) = replayed(&script(&calls[0])).await;
        let dumped = named(backup, "pg_dump");
        assert_eq!(dumped.len(), 1, "{dumped:?}");
        assert!(dumped[0].contains("--no-owner --no-privileges"));
        assert!(
            dumped[0].ends_with(" -p 5432 -U _fadogen_admin"),
            "the target is the member, reached on its own socket: {dumped:?}"
        );
        let (_, load) = replayed(&script(&calls[1])).await;
        let read = named(load.clone(), "pg_dump");
        assert!(
            read[0].ends_with(" -h host.containers.internal -p 5432 -U root"),
            "the source is the native instance, joined through the gateway: {read:?}"
        );
        let loaded = named(load, "psql");
        assert!(
            loaded
                .iter()
                .any(|call| call.contains("--single-transaction -p 5432 -U _fadogen_admin")),
            "a load that breaks halfway leaves the target empty, not half full: {loaded:?}"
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
        let podman = member_running()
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
                member_start_timeout: MEMBER_START_TIMEOUT,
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

        // The read of the member comes first, the phases follow it.
        let calls = &podman.calls()[1..];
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
        let podman = member_running()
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
                member_start_timeout: MEMBER_START_TIMEOUT,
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

    #[cfg(unix)]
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
                member_start_timeout: None,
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
        let (_, backup) = replayed(&script(&calls[2])).await;
        assert!(
            named(backup, "mariadb-dump")[0].contains("-h host.containers.internal"),
            "the backup reads the native instance"
        );
        let (_, load) = replayed(&script(&calls[3])).await;
        assert!(
            named(load, "mariadb-dump")[0].contains("--protocol=socket"),
            "the load reads the member over its own socket"
        );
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
                member_start_timeout: None,
                project_id: "ab123456",
            },
            &silent_emitter(),
        )
        .await
        .expect("the copy succeeds");

        assert_eq!(podman.calls().len(), 3);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_copy_back_starts_a_member_still_activating_and_so_waits_for_it() {
        // The way back carries no window of its own: whatever is not
        // `active` goes through `start`, which blocks until the member
        // runs, the job of a member already starting included.
        let dir = tempfile::tempdir().unwrap();
        let podman = ScriptedPodman::new()
            .ssh_output(output(3, "activating\n"))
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
                member_start_timeout: None,
                project_id: "ab123456",
            },
            &silent_emitter(),
        )
        .await
        .expect("the copy succeeds");

        let calls = podman.calls();
        assert_eq!(
            calls[1],
            PodmanCall::ssh(&["systemctl", "--user", "start", "fadogen-app-db.service"]),
            "the blocking start precedes every phase"
        );
        let (_, backup) = replayed(&script(&calls[2])).await;
        assert!(named(backup, "mariadb-dump")[0].contains("-h host.containers.internal"));
    }

    /// The plan's inputs for a project whose `.env` names a MariaDB on
    /// `env_port`, with `installed` as the machine's native services.
    fn native_inputs(env_port: u16, installed: Vec<ServiceVersion>) -> ProjectNativeInputs {
        engine_inputs(DatabaseEngine::MariaDb, "11", env_port, installed)
    }

    /// The same, for a project whose `.env` names `engine` and whose pod
    /// deposited a member of `major`.
    fn engine_inputs(
        engine: DatabaseEngine,
        major: &str,
        env_port: u16,
        installed: Vec<ServiceVersion>,
    ) -> ProjectNativeInputs {
        ProjectNativeInputs {
            project_path: PathBuf::from("/tmp/app"),
            project_id: "ab123456".into(),
            slug: "app".into(),
            volume_key: "ab123456".into(),
            derived: crate::domain::services::mode::env_services::derive_services(
                &format!(
                    "DB_CONNECTION={}\nDB_PORT={env_port}\nDB_DATABASE=app\n\
                     DB_USERNAME=app\nDB_PASSWORD=secret\n",
                    engine.connection_name()
                ),
                crate::domain::services::mode::env_services::Dialect::Laravel,
            ),
            installed,
            deposited_database: Some((engine, major.into())),
            deposited_cache: None,
            copy_due: Default::default(),
        }
    }

    fn installed_mariadb(major: &str, port: u16) -> ServiceVersion {
        installed_service(
            crate::domain::services::datastore::model::ServiceType::MariaDB,
            major,
            port,
        )
    }

    fn installed_service(
        service_type: crate::domain::services::datastore::model::ServiceType,
        major: &str,
        port: u16,
    ) -> ServiceVersion {
        ServiceVersion::new(service_type, major, "0.0.0", "sha", port)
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
        let read = NativeReturnCopy::read(&inputs, dir.path(), Platform::MACOS_ARM64)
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
            NativeReturnCopy::read(&inputs, dir.path(), Platform::MACOS_ARM64)
                .unwrap()
                .is_none()
        );
        // Nor to a machine where the instance moved off the `.env` port.
        let inputs = native_inputs(3307, vec![installed_mariadb("11", 3306)]);
        assert!(
            NativeReturnCopy::read(&inputs, dir.path(), Platform::MACOS_ARM64)
                .unwrap()
                .is_none()
        );
        // Nor for a project whose pod never deposited a database member.
        let mut inputs = native_inputs(3307, vec![installed_mariadb("11", 3307)]);
        inputs.deposited_database = None;
        assert!(
            NativeReturnCopy::read(&inputs, dir.path(), Platform::MACOS_ARM64)
                .unwrap()
                .is_none()
        );
    }

    /// Every event the copy emitted, in order.
    type RecordedEvents = Arc<Mutex<Vec<(String, serde_json::Value)>>>;

    /// An empty gzip stream, base64-encoded: the smallest thing a restore
    /// can be handed that its own pipe reads to the end.
    #[cfg(unix)]
    const EMPTY_BACKUP: &str = "H4sIAAAAAAAAAwMAAAAAAAAAAAA=";

    /// The clients of both engines, as fakes on a PATH of their own: each
    /// writes the line it was called with to `calls`, the variables a
    /// client reads from its environment first, then the ones that are
    /// handed SQL give it back on standard output, so what the shell gives a
    /// server comes back there, and the others only answer.
    ///
    /// The fakes are `/bin/sh` scripts found on `PATH`, as the clients are
    /// in the images, so they and every test that runs a script against
    /// them build on Unix only. The scripts themselves are the same on every
    /// host, so Linux and macOS cover them for Windows too.
    #[cfg(unix)]
    struct FakeClients {
        dir: tempfile::TempDir,
    }

    #[cfg(unix)]
    impl FakeClients {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let bin = dir.path().join("bin");
            std::fs::create_dir(&bin).unwrap();
            let log = dir.path().join("calls");
            // One write per call: both ends of a pipe log at once, and a
            // line written in pieces would interleave with the other's.
            let record = format!(
                "#!/bin/sh\nline=\"${{PGOPTIONS+PGOPTIONS=$PGOPTIONS }}${{PGDATABASE+PGDATABASE=$PGDATABASE }}${{MYSQL_PWD+MYSQL_PWD=$MYSQL_PWD }}${{0##*/}}\"\n\
                 for arg do line=\"$line $arg\"; done\nprintf '%s\\n' \"$line\" >> \"{}\"\n",
                log.display()
            );
            for program in ["psql", "mariadb", "mysql"] {
                crate::shared::test_exec::write_executable(
                    &bin.join(program),
                    &format!("{record}cat\n"),
                    0o755,
                );
            }
            for program in [
                "pg_dump",
                "pg_isready",
                "mariadb-dump",
                "mariadb-admin",
                "mysqldump",
                "mysqladmin",
            ] {
                crate::shared::test_exec::write_executable(&bin.join(program), &record, 0o755);
            }
            Self { dir }
        }

        /// Runs `script`, as rendered, by a real shell from the fakes' own
        /// directory.
        async fn run(&self, script: &str) -> std::process::Output {
            tokio::process::Command::new("sh")
                .arg("-c")
                .arg(script)
                .current_dir(self.dir.path())
                .env(
                    "PATH",
                    format!(
                        "{}:{}",
                        self.dir.path().join("bin").display(),
                        std::env::var("PATH").unwrap_or_default()
                    ),
                )
                .env_remove("PGOPTIONS")
                .env_remove("PGDATABASE")
                .env_remove("MYSQL_PWD")
                .output()
                .await
                .unwrap()
        }

        /// Every call a client received, in order.
        fn calls(&self) -> Vec<String> {
            std::fs::read_to_string(self.dir.path().join("calls"))
                .unwrap_or_default()
                .lines()
                .map(str::to_string)
                .collect()
        }
    }

    /// One phase run by a real shell against [`FakeClients`], its two
    /// channels kept apart, with every call a client received. A phase that
    /// does not run at all is a failure of its own: these scripts are
    /// written for the `/bin/sh` of the images.
    #[cfg(unix)]
    async fn run_phase_with_calls(
        copy: &DataCopy<'_>,
        phase: Phase,
    ) -> (String, String, Vec<String>) {
        let script = engine_script(copy, phase, Some(EMPTY_BACKUP)).unwrap();
        let clients = FakeClients::new();
        let output = clients
            .run(&String::from_utf8(script.render()).unwrap())
            .await;
        assert!(
            output.status.success(),
            "{phase:?} did not run: {}\n{}",
            String::from_utf8_lossy(&output.stderr),
            String::from_utf8_lossy(&script.render())
        );
        (
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
            clients.calls(),
        )
    }

    #[cfg(unix)]
    async fn run_phase(copy: &DataCopy<'_>, phase: Phase) -> (String, String) {
        let (stdout, stderr, _) = run_phase_with_calls(copy, phase).await;
        (stdout, stderr)
    }

    /// The calls of one phase to `program`.
    #[cfg(unix)]
    async fn calls_to(copy: &DataCopy<'_>, phase: Phase, program: &str) -> Vec<String> {
        let (_, _, calls) = run_phase_with_calls(copy, phase).await;
        named(calls, program)
    }

    /// The calls among `calls` to `program`.
    #[cfg(unix)]
    fn named(calls: Vec<String>, program: &str) -> Vec<String> {
        calls
            .into_iter()
            .filter(|call| {
                call.split(' ')
                    .find(|word| !word.contains('='))
                    .is_some_and(|word| word == program)
            })
            .collect()
    }

    /// A script the port recorded, run against [`FakeClients`]: what it
    /// handed the clients on standard output and error, and every call.
    #[cfg(unix)]
    async fn replayed(script: &str) -> (String, Vec<String>) {
        let clients = FakeClients::new();
        let output = clients.run(script).await;
        assert!(output.status.success(), "{output:?}\n{script}");
        (
            format!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            ),
            clients.calls(),
        )
    }

    /// What the target's clients were handed by one phase, on whichever
    /// channel that phase leaves them speaking on: the backup's own phase
    /// keeps standard output for the encoder alone.
    #[cfg(unix)]
    async fn handed_to_the_target(copy: &DataCopy<'_>, phase: Phase) -> String {
        let (stdout, stderr) = run_phase(copy, phase).await;
        format!("{stdout}{stderr}")
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_postgresql_copy_hands_each_side_the_rows_under_its_own_role() {
        // The two sides share no role: in the pod the objects belong to the
        // role every application login starts its sessions as, so the
        // project's own login can migrate what the copy brought in;
        // natively they belong to the superuser the `.env` names. The dump
        // carries no owner, and each side's load names its own.
        let dir = tempfile::tempdir().unwrap();
        for (direction, owner) in [
            (CopyDirection::ToContainer, "_fadogen_owner"),
            (CopyDirection::ToNative, "root"),
        ] {
            let copy = DataCopy {
                direction,
                member: postgres_member(),
                gateway: "host.containers.internal",
                backup_dir: dir.path(),
                member_start_timeout: MEMBER_START_TIMEOUT,
                project_id: "ab123456",
            };
            let loads = calls_to(&copy, Phase::Load, "psql").await;
            assert!(
                loads.iter().any(|call| call
                    .starts_with(&format!("PGOPTIONS=-c role={owner} PGDATABASE=app psql"))),
                "{direction:?} loads under the target's own role: {loads:?}"
            );
            let dumps = calls_to(&copy, Phase::Load, "pg_dump").await;
            assert!(
                dumps
                    .iter()
                    .all(|call| call.contains("--no-owner --no-privileges")),
                "{direction:?} reads no owner it could not restore: {dumps:?}"
            );
            for phase in [Phase::Load, Phase::Restore] {
                let handed = handed_to_the_target(&copy, phase).await;
                assert!(
                    handed.contains("DROP DATABASE IF EXISTS %I WITH (FORCE)"),
                    "{phase:?} empties a database the project may still hold open: {handed}"
                );
                assert!(
                    handed.contains(&format!("CREATE DATABASE %I OWNER %I', 'app', '{owner}'")),
                    "{phase:?} builds it again for {owner}: {handed}"
                );
            }
            // A target with no database yet is saved as an empty one rather
            // than refusing the switch, and nothing it holds is dropped.
            let saved = handed_to_the_target(&copy, Phase::Backup).await;
            assert!(saved.contains("WHERE NOT EXISTS"));
            assert!(!saved.contains("DROP DATABASE"));
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_backup_phase_yields_nothing_but_the_backup() {
        // Standard output is the channel the backup travels on, and the
        // host decodes what comes back whole. Both families run an
        // administrative client before the dump, and one that answers
        // there, psql acknowledges every statement it is handed, glues
        // its words in front of the base64, shifts the padding off a
        // multiple of four, and the switch fails on a backup nothing can
        // read. The stubbed clients hand their whole payload back, which is
        // louder than either real one.
        let dir = tempfile::tempdir().unwrap();
        for engine in [
            DatabaseEngine::MariaDb,
            DatabaseEngine::MySql,
            DatabaseEngine::PostgreSql,
        ] {
            let copy = DataCopy {
                direction: CopyDirection::ToContainer,
                member: member_of(engine),
                gateway: "host.containers.internal",
                backup_dir: dir.path(),
                member_start_timeout: MEMBER_START_TIMEOUT,
                project_id: "ab123456",
            };
            let (saved, said) = run_phase(&copy, Phase::Backup).await;
            let bytes = decode_base64(&saved)
                .unwrap_or_else(|e| panic!("{engine:?} saved more than its backup: {e}\n{saved}"));
            assert!(
                bytes.starts_with(&[0x1f, 0x8b]),
                "{engine:?} saved the gzip stream the restore reads back: {bytes:?}"
            );
            // Nothing was silenced to get there: the client still says what
            // it was handed, on the channel that carries no data.
            assert!(
                said.contains("CREATE DATABASE"),
                "{engine:?} keeps its administrative client audible: {said}"
            );
        }
    }

    #[cfg(unix)]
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
        // Each family renders that name its own way, and both are written
        // out here rather than read back off the code: the mysql family
        // quotes an identifier in backticks, PostgreSQL hands the server a
        // string literal, where a quote is doubled, for `format('%I', …)` to
        // turn into one.
        for (engine, addressed) in [
            (DatabaseEngine::MariaDb, "`x'; touch "),
            (DatabaseEngine::MySql, "`x'; touch "),
            (DatabaseEngine::PostgreSql, "'x''; touch "),
        ] {
            let mut member = member_of(engine);
            member.database = hostile;
            let copy = DataCopy {
                direction: CopyDirection::ToContainer,
                member,
                gateway: "host.containers.internal",
                backup_dir: dir.path(),
                member_start_timeout: MEMBER_START_TIMEOUT,
                project_id: "ab123456",
            };
            for phase in [Phase::Backup, Phase::Load, Phase::Restore] {
                // The clients are replaced by `cat`, so what the shell hands
                // a server is what comes back on standard output: anything
                // the name managed to execute would show up there too.
                let printed = handed_to_the_target(&copy, phase).await;
                assert!(
                    !witness.exists(),
                    "{engine:?} {phase:?} ran the name instead of quoting it: {printed}"
                );
                assert!(
                    printed.contains(addressed) && printed.contains("broke-out; #"),
                    "{engine:?} {phase:?} must still address the database it was given: {printed}"
                );
            }
        }
    }

    #[test]
    fn a_mysql_project_is_handed_the_copy_of_its_member() {
        // MySQL crosses on the shared frame since #145, the last engine to
        // join it: the door lets it through on the rule of same major, with
        // the member's own bootstrap credential and the port the `.env`
        // names.
        let dir = tempfile::tempdir().unwrap();
        let inputs = engine_inputs(
            DatabaseEngine::MySql,
            "9",
            3306,
            vec![installed_service(
                crate::domain::services::datastore::model::ServiceType::MySQL,
                "9",
                3306,
            )],
        );
        let bootstrapped = database::administrator_password(
            dir.path(),
            "app",
            "ab123456",
            DatabaseEngine::MySql,
            "9",
        )
        .unwrap();
        let read = NativeReturnCopy::read(&inputs, dir.path(), Platform::MACOS_ARM64)
            .unwrap()
            .expect("the data can cross");
        let copy = read.copy(dir.path());
        assert_eq!(copy.member.engine, DatabaseEngine::MySql);
        assert_eq!(copy.member.major, "9");
        assert_eq!(copy.member.port, 3306);
        assert_eq!(copy.member.database, "app");
        assert_eq!(copy.member.administrator_password, bootstrapped);
    }

    #[test]
    fn a_postgresql_project_is_handed_the_copy_of_its_member() {
        // PostgreSQL crosses on the shared frame since #143: the door lets
        // it through on the rule of same major, with the member's own
        // bootstrap credential and the port the `.env` names.
        let dir = tempfile::tempdir().unwrap();
        let inputs = engine_inputs(
            DatabaseEngine::PostgreSql,
            "17",
            5432,
            vec![installed_service(
                crate::domain::services::datastore::model::ServiceType::PostgreSQL,
                "17",
                5432,
            )],
        );
        let bootstrapped = database::administrator_password(
            dir.path(),
            "app",
            "ab123456",
            DatabaseEngine::PostgreSql,
            "17",
        )
        .unwrap();
        let read = NativeReturnCopy::read(&inputs, dir.path(), Platform::MACOS_ARM64)
            .unwrap()
            .expect("the data can cross");
        let copy = read.copy(dir.path());
        assert_eq!(copy.member.engine, DatabaseEngine::PostgreSql);
        assert_eq!(copy.member.major, "17");
        assert_eq!(copy.member.port, 5432);
        assert_eq!(copy.member.database, "app");
        assert_eq!(copy.member.administrator_password, bootstrapped);
    }

    #[test]
    fn a_member_whose_administrator_was_never_written_crosses_nothing() {
        // The administrator is bootstrapped with the member's volume: no
        // file means no member ever ran, so there is nothing to read. Making
        // a fresh one here would hand the copy a credential no server knows.
        let dir = tempfile::tempdir().unwrap();
        let inputs = native_inputs(3307, vec![installed_mariadb("11", 3307)]);
        assert!(
            NativeReturnCopy::read(&inputs, dir.path(), Platform::MACOS_ARM64)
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
        let read = NativeReturnCopy::read(&inputs, dir.path(), Platform::MACOS_ARM64)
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
            member_start_timeout: MEMBER_START_TIMEOUT,
            project_id: "ab123456",
        };
        assert!(!copy.member_copy().is_due());

        let podman = member_running()
            .ssh_output(output(0, "H4sIAAAAAAAAA+3BMQ==\n"))
            .ssh_output(output(21, ""))
            .ssh_output(output(0, ""));
        copy_database(&podman, &copy, &silent_emitter())
            .await
            .expect_err("the copy fails");
        assert!(copy.member_copy().is_due(), "the retry must copy again");

        // The other direction's own failure never triggers the way in: a
        // refused return would otherwise overwrite the member at the next
        // redeposit.
        let back = DataCopy {
            direction: CopyDirection::ToNative,
            ..copy
        };
        assert!(!back.member_copy().is_due() || backup_path(&back) != backup_path(&copy));

        let podman = member_running()
            .ssh_output(output(0, "H4sIAAAAAAAAA+3BMQ==\n"))
            .ssh_output(output(0, ""));
        copy_database(&podman, &copy, &silent_emitter())
            .await
            .expect("the retry succeeds");
        assert!(
            !copy.member_copy().is_due(),
            "a landed copy is no longer due"
        );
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
    async fn the_copy_announces_each_phase_it_runs() {
        // A logical dump never announces its size, so the copy names what
        // it is doing instead of counting bytes. The gesture around it is
        // what closes the project's copy, once for its two members.
        let dir = tempfile::tempdir().unwrap();
        let copy = DataCopy {
            direction: CopyDirection::ToContainer,
            member: member(),
            gateway: "host.containers.internal",
            backup_dir: dir.path(),
            member_start_timeout: MEMBER_START_TIMEOUT,
            project_id: "ab123456",
        };

        let podman = member_running()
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
            ]
        );

        let podman = member_running()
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
        assert_eq!(phases, vec!["savingTarget", "copying", "restoringTarget"]);
    }

    #[test]
    fn one_gesture_closes_a_project_once_whatever_its_members_did() {
        // A project has two members and one gesture: the page listens for
        // exactly one closing event, and what it says is whether any of
        // the project's data crossed. A member that failed is what
        // surfaces, even beside one that landed.
        for (outcomes, announced, fails) in [
            (vec![Ok(())], Some("copied"), false),
            (vec![], Some("skipped"), false),
            (
                vec![
                    Ok(()),
                    Err(ServiceError::DataCopyFailed {
                        name: "app".into(),
                        detail: "the data could not be copied".into(),
                    }),
                ],
                Some("failed"),
                true,
            ),
        ] {
            let (emitter, events) = recording_emitter();
            let mut project = ProjectCopy::default();
            for outcome in outcomes {
                project.record(outcome);
            }
            assert_eq!(
                project.close(&emitter, "ab123456", "app", true).is_err(),
                fails
            );
            let closings: Vec<String> = events
                .lock()
                .unwrap()
                .iter()
                .filter(|(event, _)| event == events::MODE_DATA_COPY_COMPLETE)
                .map(|(_, payload)| payload["outcome"].as_str().unwrap_or_default().to_string())
                .collect();
            assert_eq!(closings, announced.into_iter().collect::<Vec<_>>());
        }
        // A redeposit with nothing to copy says nothing at all: the
        // developer made no gesture that carries data.
        let (emitter, events) = recording_emitter();
        ProjectCopy::default()
            .close(&emitter, "ab123456", "app", false)
            .unwrap();
        assert!(events.lock().unwrap().is_empty());
    }

    fn postgres_into_the_container(dir: &Path) -> DataCopy<'_> {
        DataCopy {
            member: postgres_member(),
            ..into_the_container(dir)
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_extension_probe_asks_the_native_catalog_what_only_a_superuser_creates() {
        // The load runs under the owner role, which cannot create an
        // extension reserved to a superuser (#169). The source's own catalog
        // says which ones it carries, so the copy asks it before touching
        // the target, and never reads what a client printed (issue #309).
        let dir = tempfile::tempdir().unwrap();
        let copy = postgres_into_the_container(dir.path());
        let probe = String::from_utf8(postgres_extensions_probe(&copy).unwrap().render()).unwrap();
        let clients = FakeClients::new();
        let output = clients.run(&probe).await;
        assert!(output.status.success(), "{output:?}");
        let calls = clients.calls();
        let catalog = named(calls.clone(), "psql");
        assert_eq!(catalog.len(), 1, "{calls:?}");
        let client = &catalog[0];
        assert!(
            client.ends_with("-h host.containers.internal -p 5432 -U root"),
            "the source is the native instance, joined as the copy joins it: {client}"
        );
        assert!(
            client.starts_with("PGDATABASE=app psql"),
            "in the project's own database, and as the native superuser, not the owner: {client}"
        );
        assert!(
            client.contains(" -q -At "),
            "one bare name per line, no command tag: {client}"
        );
        assert!(client.contains("ON_ERROR_STOP=1"));
        let ready = named(calls, "pg_isready");
        assert!(
            !ready.is_empty()
                && ready
                    .iter()
                    .all(|call| call.contains("-h host.containers.internal")),
            "only the source is waited for: {ready:?}"
        );

        // What the client is handed, read back from its standard output.
        let handed = String::from_utf8(output.stdout).unwrap();
        assert!(
            handed.starts_with(POSTGRES_SQL_PREAMBLE),
            "the search path is pinned first: {handed}"
        );
        assert!(
            handed.contains(
                "FROM pg_extension e LEFT JOIN pg_available_extension_versions v ON v.name = \
                 e.extname AND v.version = e.extversion WHERE v.name IS NULL OR (v.superuser \
                 AND NOT v.trusted)"
            ),
            "an extension that needs no superuser, trusted or not, is left alone, and one \
             with no metadata is kept: {handed}"
        );
        assert!(
            handed.contains(
                "SELECT CASE WHEN v.name IS NOT NULL AND e.extname ~ '^[A-Za-z0-9_-]+$' THEN \
                 e.extname ELSE '?' END"
            ),
            "a name that cannot be shown prints a mark, never a blank line: {handed}"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_database_name_cannot_break_out_of_the_extension_probe() {
        let dir = tempfile::tempdir().unwrap();
        let witness = dir.path().join("broke-out");
        let hostile = format!("x'; touch {}; #", witness.display());
        let mut member = postgres_member();
        member.database = &hostile;
        let copy = DataCopy {
            member,
            ..into_the_container(dir.path())
        };
        let probe = String::from_utf8(postgres_extensions_probe(&copy).unwrap().render()).unwrap();
        let clients = FakeClients::new();
        let output = clients.run(&probe).await;
        assert!(output.status.success(), "{output:?}");
        assert!(!witness.exists(), "the name ran instead of being a value");
        let calls = clients.calls();
        assert!(
            calls
                .iter()
                .any(|call| call.starts_with(&format!("PGDATABASE={hostile} psql "))),
            "the name reaches the client intact: {calls:?}"
        );
    }

    #[tokio::test]
    async fn a_source_carrying_a_superuser_extension_is_refused_before_any_backup() {
        // The load under the owner role would fail on it anyway: the copy
        // is refused while the target is still intact, and the developer is
        // told which extensions to drop (issue #309).
        let dir = tempfile::tempdir().unwrap();
        let podman = member_running().ssh_output(output(0, "adminpack\npg_stat_statements\n"));
        let (emitter, events) = recording_emitter();

        let failure = copy_database(&podman, &postgres_into_the_container(dir.path()), &emitter)
            .await
            .expect_err("the copy is refused");

        let ServiceError::UntrustedPostgresExtensions { name, extensions } = &failure else {
            panic!("{failure}");
        };
        assert_eq!(name, "app");
        assert_eq!(extensions, &["adminpack", "pg_stat_statements"]);
        // The read of the member, then the probe, and nothing else.
        let calls = podman.calls();
        assert_eq!(calls.len(), 2, "{calls:?}");
        assert!(script(&calls[1]).contains("pg_available_extension_versions"));
        assert!(
            std::fs::read_dir(dir.path()).is_ok_and(|mut entries| entries.next().is_none()),
            "no backup was taken"
        );
        assert!(events.lock().unwrap().is_empty(), "no phase was announced");
    }

    #[tokio::test]
    async fn a_source_with_no_superuser_extension_copies_as_before() {
        let dir = tempfile::tempdir().unwrap();
        let podman = member_running()
            .ssh_output(output(0, ""))
            .ssh_output(output(0, "H4sIAAAAAAAAA+3BMQ==\n"))
            .ssh_output(output(0, ""));

        copy_database(
            &podman,
            &postgres_into_the_container(dir.path()),
            &silent_emitter(),
        )
        .await
        .expect("the copy succeeds");

        let calls = &podman.calls()[1..];
        assert_eq!(calls.len(), 3, "probe, save, load");
        assert!(script(&calls[0]).contains("pg_available_extension_versions"));
        assert!(script(&calls[1]).contains("pg_dump"));
        assert!(script(&calls[2]).contains("--single-transaction"));
    }

    #[tokio::test]
    async fn a_probe_that_cannot_run_refuses_the_copy_before_any_backup() {
        // A source out of reach, or a database it does not hold: the probe
        // fails, and what it printed stays out of the error.
        let dir = tempfile::tempdir().unwrap();
        let podman = member_running().ssh_output(CommandOutput {
            code: Some(2),
            stdout: String::new(),
            stderr: "FATAL:  database \"app\" does not exist".into(),
        });

        let failure = copy_database(
            &podman,
            &postgres_into_the_container(dir.path()),
            &silent_emitter(),
        )
        .await
        .expect_err("the copy is refused");

        let ServiceError::DataCopyFailed { name, detail } = &failure else {
            panic!("{failure}");
        };
        assert_eq!(name, "app");
        assert_eq!(
            detail,
            "the extensions of the native database could not be read, the target was left untouched"
        );
        assert_eq!(podman.calls().len(), 2);
        assert!(
            std::fs::read_dir(dir.path()).is_ok_and(|mut entries| entries.next().is_none()),
            "no backup was taken"
        );
    }

    #[tokio::test]
    async fn the_way_back_to_native_probes_nothing() {
        // The way back loads as the native superuser, which creates any
        // extension the member carries.
        let dir = tempfile::tempdir().unwrap();
        let podman = member_running()
            .ssh_output(output(0, "H4sIAAAAAAAAA+3BMQ==\n"))
            .ssh_output(output(0, ""));
        let copy = DataCopy {
            direction: CopyDirection::ToNative,
            member_start_timeout: None,
            ..postgres_into_the_container(dir.path())
        };

        copy_database(&podman, &copy, &silent_emitter())
            .await
            .expect("the copy succeeds");

        let calls = &podman.calls()[1..];
        assert_eq!(calls.len(), 2, "save, load");
        for call in calls {
            assert!(!script(call).contains("pg_available_extension_versions"));
        }
    }

    #[test]
    fn only_a_plausible_extension_name_is_named_from_the_probe() {
        assert_eq!(superuser_extensions(""), Some(vec![]));
        assert_eq!(
            superuser_extensions("pg_stat_statements\n"),
            Some(vec!["pg_stat_statements".to_string()])
        );
        assert_eq!(
            superuser_extensions("adminpack\npg_stat_statements\nuuid-ossp\n"),
            Some(
                ["adminpack", "pg_stat_statements", "uuid-ossp"]
                    .map(String::from)
                    .to_vec()
            )
        );
        // A line of another shape never reaches the error, and it is not
        // read as no extension either: a custom extension may be named
        // `acme.audit`, and the load would be refused it all the same.
        assert_eq!(superuser_extensions("acme.audit\n"), None);
        assert_eq!(superuser_extensions("hstore\nx';\n"), None);
        // The mark the query prints for an extension it does not name, and
        // a blank line, which the query never prints for a row, both refuse.
        assert_eq!(superuser_extensions("?\n"), None);
        assert_eq!(superuser_extensions("hstore\n?\n"), None);
        assert_eq!(superuser_extensions("\n"), None);
        assert_eq!(superuser_extensions("hstore\n \n"), None);
    }

    #[tokio::test]
    async fn a_probe_naming_an_extension_it_cannot_show_still_refuses_the_copy() {
        for printed in ["acme.audit\n", "?\n"] {
            let dir = tempfile::tempdir().unwrap();
            let podman = member_running().ssh_output(output(0, printed));

            let failure = copy_database(
                &podman,
                &postgres_into_the_container(dir.path()),
                &silent_emitter(),
            )
            .await
            .expect_err("the copy is refused");

            let ServiceError::DataCopyFailed { name, detail } = &failure else {
                panic!("{failure}");
            };
            assert_eq!(name, "app");
            assert!(!detail.contains("acme"), "{detail}");
            assert!(detail.contains("cannot bring into the pod"), "{detail}");
            assert_eq!(podman.calls().len(), 2, "no phase followed the probe");
            assert!(
                std::fs::read_dir(dir.path()).is_ok_and(|mut entries| entries.next().is_none()),
                "no backup was taken"
            );
        }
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

    /// The start timeout a project member's Unit writes, as a copy into the
    /// container is handed it.
    const MEMBER_START_TIMEOUT: Option<std::time::Duration> =
        Some(std::time::Duration::from_secs(90));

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
            command: &[&str],
            _: Option<&Script>,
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
        async fn exec_script(
            &self,
            _: &str,
            script: &Script,
        ) -> crate::infra::podman::Result<CommandOutput> {
            Ok(exec_in(&self.member, script).await)
        }
    }

    async fn exec_in(container: &str, script: &Script) -> CommandOutput {
        let mut child = tokio::process::Command::new("podman")
            .args(["exec", "-i", container, "sh", "-s"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("podman exec");
        let mut input = child.stdin.take().expect("stdin");
        input
            .write_all(&script.render())
            .await
            .expect("write stdin");
        input.shutdown().await.expect("close stdin");
        drop(input);
        child.wait_with_output().await.expect("exec output").into()
    }

    fn silent_emitter() -> EventEmitter {
        std::sync::Arc::new(|_: &str, _: serde_json::Value| {})
    }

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

    /// The bench's network and the names its two servers take.
    fn start_bench(slug: &str, suffix: &str) -> CopyBench {
        let bench = CopyBench {
            member: catalog::project_database_container_name(slug),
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
        bench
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
            password: "secret".into(),
            options: vec![],
            url_scheme: None,
        }
    }

    /// The member, exactly as the catalog renders it for a project. Its
    /// administrator travels through this process's own environment, never
    /// on the command line.
    async fn start_member(bench: &CopyBench, slug: &str, database: &ProjectDatabase) {
        let spec = catalog::ProjectPodSpec {
            slug,
            path: Path::new("/tmp"),
            webroot: Path::new("/tmp/public"),
            php_version: "8.4",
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

    #[tokio::test]
    #[ignore = "requires an explicitly isolated Podman host; CI runs it"]
    async fn a_mariadb_project_carries_its_data_across_both_switches() {
        a_project_of_the_mysql_family_carries_its_data(DatabaseEngine::MariaDb).await;
    }

    #[tokio::test]
    #[ignore = "requires an explicitly isolated Podman host; CI runs it"]
    async fn a_mysql_project_carries_its_data_across_both_switches() {
        a_project_of_the_mysql_family_carries_its_data(DatabaseEngine::MySql).await;
    }

    /// The copy of one engine of the mysql family, both ways, against the
    /// image the catalog pins for its highest major. The two engines share
    /// every line of this: the SQL, the checksum both sides must agree on
    /// and the frame around them, only the binaries differ.
    async fn a_project_of_the_mysql_family_carries_its_data(engine: DatabaseEngine) {
        assert_eq!(
            std::env::var("FADOGEN_DISPOSABLE_DATABASE_TESTS").as_deref(),
            Ok("1")
        );
        let dir = tempfile::tempdir().unwrap();
        let suffix = uuid::Uuid::new_v4().simple().to_string();
        let slug = format!("copy{}", &suffix[..8]);
        let major = catalog::highest_database_major(engine);
        let port = 3306;
        let database = "app";
        let administrator_password =
            database::administrator_password(dir.path(), &slug, "test", engine, major).unwrap();
        let bench = start_bench(&slug, &suffix);
        let db = bench_database(engine, major, port, &administrator_password);
        start_member(&bench, &slug, &db).await;
        start_native(&bench, engine, major, port).await;

        let member_admin = Admin {
            container: &bench.member,
            engine,
            user: NATIVE_ADMINISTRATOR,
            password: &administrator_password,
            port,
        };
        let native_admin = Admin {
            container: &bench.native,
            engine,
            user: NATIVE_ADMINISTRATOR,
            password: "",
            port,
        };
        member_admin.wait_ready().await;
        native_admin.wait_ready().await;

        // The identity the project's `.env` names, created in the member
        // exactly as a switch into the Container mode creates it, before
        // anything crosses.
        database::reconcile(&bench, &bench.member, &db)
            .await
            .expect("the member's identity is reconciled");

        // The project's data, on the native side it is about to leave.
        assert!(
            native_admin
                .run(
                    None,
                    &format!(
                        "CREATE DATABASE `{database}`; CREATE TABLE `{database}`.`durable` (id \
                         INT PRIMARY KEY, label VARCHAR(64)); INSERT INTO `{database}`.`durable` \
                         VALUES (1, 'native'), (2, 'data');"
                    ),
                )
                .await
                .success()
        );
        let native_fingerprint = native_admin.fingerprint(database, "durable").await;

        let member = DatabaseMember {
            slug: &slug,
            volume_key: "test",
            engine,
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
            member_start_timeout: MEMBER_START_TIMEOUT,
            project_id: "test",
        };
        copy_database(&bench, &into_container, &silent_emitter())
            .await
            .expect("the data crosses into the member");
        assert_eq!(
            member_admin.fingerprint(database, "durable").await,
            native_fingerprint,
            "the member holds exactly what the native instance held"
        );
        assert!(
            !backups
                .join(backup_of(&slug, engine, major, "to-container"))
                .exists(),
            "a successful copy leaves no backup behind"
        );

        // The project works in its pod, then comes back: what it wrote
        // there travels the other way, and the native side ends up holding
        // exactly the member's rows.
        assert!(
            member_admin
                .run(
                    Some(database),
                    "INSERT INTO `durable` VALUES (3, 'written in the pod');",
                )
                .await
                .success()
        );
        let member_fingerprint = member_admin.fingerprint(database, "durable").await;
        assert_ne!(member_fingerprint, native_fingerprint);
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
            native_admin.fingerprint(database, "durable").await,
            member_fingerprint,
            "the native instance holds exactly what the member held"
        );
        assert_eq!(
            member_admin.fingerprint(database, "durable").await,
            member_fingerprint,
            "the source side is only ever read"
        );

        // The identity the reconciliation created survives the copy: the
        // project's own login still reaches its database.
        let mut login = Script::new();
        login
            .var("CLIENT", MysqlClient::Shell.binary(engine))
            .unwrap()
            .var("PORT", port.to_string())
            .unwrap()
            .var("DATABASE", database)
            .unwrap()
            .line(
                "printf 'SELECT COUNT(*) FROM `durable`;\\n' | MYSQL_PWD=secret \"$CLIENT\" \
                 --protocol=tcp -h127.0.0.1 -P\"$PORT\" -uapp --database=\"$DATABASE\" \
                 --batch --skip-column-names",
            );
        let probe = exec_in(&bench.member, &login).await;
        assert!(probe.success(), "the project's own login: {}", probe.stderr);
        assert_eq!(probe.stdout.trim(), "3");
    }

    #[tokio::test]
    #[ignore = "requires an explicitly isolated Podman host; CI runs it"]
    async fn a_postgresql_project_carries_its_data_across_both_switches() {
        assert_eq!(
            std::env::var("FADOGEN_DISPOSABLE_DATABASE_TESTS").as_deref(),
            Ok("1")
        );
        let dir = tempfile::tempdir().unwrap();
        let suffix = uuid::Uuid::new_v4().simple().to_string();
        let slug = format!("copy{}", &suffix[..8]);
        let engine = DatabaseEngine::PostgreSql;
        let major = catalog::highest_database_major(engine);
        let port = 5432;
        let database = "app";
        let administrator_password =
            database::administrator_password(dir.path(), &slug, "test", engine, major).unwrap();
        let bench = start_bench(&slug, &suffix);
        let db = bench_database(engine, major, port, &administrator_password);
        start_member(&bench, &slug, &db).await;
        start_native(&bench, engine, major, port).await;

        // The member runs under the reserved superuser the catalog
        // bootstraps it with; the stand-in under the passwordless one
        // `initdb -U root` leaves on the host.
        let member_admin = Admin {
            container: &bench.member,
            engine,
            user: database::POSTGRES_ADMIN,
            password: &administrator_password,
            port,
        };
        let native_admin = Admin {
            container: &bench.native,
            engine,
            user: NATIVE_ADMINISTRATOR,
            password: "",
            port,
        };
        member_admin.wait_ready().await;
        native_admin.wait_ready().await;

        // The identity the project's `.env` names, created in the member
        // exactly as a switch into the Container mode creates it: the
        // owner role, the login that starts its sessions as that role, and
        // the HBA rules that let it in.
        database::reconcile(&bench, &bench.member, &db)
            .await
            .expect("the member's identity is reconciled");

        // The project's data, on the native side it is about to leave.
        assert!(
            native_admin
                .run(None, &format!("CREATE DATABASE \"{database}\";"))
                .await
                .success()
        );
        assert!(
            native_admin
                .run(
                    Some(database),
                    "CREATE TABLE durable (id int PRIMARY KEY, label text);\nINSERT INTO durable \
                     VALUES (1, 'native'), (2, 'data');",
                )
                .await
                .success()
        );
        let native_fingerprint = native_admin.fingerprint(database, "durable").await;

        let member = DatabaseMember {
            slug: &slug,
            volume_key: "test",
            engine,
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
            member_start_timeout: MEMBER_START_TIMEOUT,
            project_id: "test",
        };
        copy_database(&bench, &into_container, &silent_emitter())
            .await
            .expect("the data crosses into the member");
        assert_eq!(
            member_admin.fingerprint(database, "durable").await,
            native_fingerprint,
            "the member holds exactly what the native instance held"
        );
        assert!(
            !backups
                .join(backup_of(&slug, engine, major, "to-container"))
                .exists(),
            "a successful copy leaves no backup behind"
        );

        // What the copy loaded belongs to the owner role, so the login the
        // `.env` names migrates it: a Laravel migration alters a table the
        // copy brought in and creates one of its own. Without the handover
        // those objects would belong to the administrator and the project
        // would be locked out of its own schema.
        let mut application = Script::new();
        application
            .var("PGPASSWORD", &db.password)
            .unwrap()
            .var("PGDATABASE", database)
            .unwrap()
            .var("PORT", port.to_string())
            .unwrap()
            .var("LOGIN", &db.username)
            .unwrap()
            .var(
                "SQL",
                "ALTER TABLE durable ADD COLUMN note text;\nCREATE TABLE migrated (id int \
                 PRIMARY KEY);\nINSERT INTO migrated VALUES (1);\nINSERT INTO durable VALUES \
                 (3, 'written in the pod', 'migrated');\n",
            )
            .unwrap()
            .line("export PGPASSWORD PGDATABASE")
            .line(
                "printf '%s' \"$SQL\" | psql -X --no-password -v ON_ERROR_STOP=1 -At -h 127.0.0.1 \
                 -p \"$PORT\" -U \"$LOGIN\"",
            );
        let migration = exec_in(&bench.member, &application).await;
        assert!(
            migration.success(),
            "the project's own login migrates what the copy brought in: {}",
            migration.stderr
        );

        // The project comes back: what it wrote in its pod travels the
        // other way, schema included, and the native side ends up holding
        // exactly the member's rows.
        let member_fingerprint = member_admin.fingerprint(database, "durable").await;
        assert_ne!(member_fingerprint, native_fingerprint);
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
            native_admin.fingerprint(database, "durable").await,
            member_fingerprint,
            "the native instance holds exactly what the member held"
        );
        assert_eq!(
            member_admin.fingerprint(database, "durable").await,
            member_fingerprint,
            "the source side is only ever read"
        );
        assert_eq!(
            native_admin
                .run(Some(database), "SELECT count(*) FROM migrated;")
                .await
                .stdout
                .trim(),
            "1",
            "the table the migration created crossed with the rows"
        );
    }

    #[tokio::test]
    #[ignore = "requires an explicitly isolated Podman host; CI runs it"]
    async fn a_postgresql_source_carrying_a_superuser_extension_is_refused_under_every_major() {
        assert_eq!(
            std::env::var("FADOGEN_DISPOSABLE_DATABASE_TESTS").as_deref(),
            Ok("1")
        );
        for major in catalog::database_majors(DatabaseEngine::PostgreSql) {
            a_postgresql_source_is_probed_for_superuser_extensions(major).await;
        }
    }

    /// The probe of issue #309 against one pinned major: a fresh database
    /// names nothing, `plpgsql` included; `pg_stat_statements` refuses the
    /// copy before the target is touched; `pgcrypto` and `citext`, trusted
    /// extensions, cross under the owner role.
    async fn a_postgresql_source_is_probed_for_superuser_extensions(major: &str) {
        let dir = tempfile::tempdir().unwrap();
        let suffix = uuid::Uuid::new_v4().simple().to_string();
        let slug = format!("probe{}", &suffix[..8]);
        let engine = DatabaseEngine::PostgreSql;
        let port = 5432;
        let database = "app";
        let administrator_password =
            database::administrator_password(dir.path(), &slug, "test", engine, major).unwrap();
        let bench = start_bench(&slug, &suffix);
        let db = bench_database(engine, major, port, &administrator_password);
        start_member(&bench, &slug, &db).await;
        start_native(&bench, engine, major, port).await;
        let member_admin = Admin {
            container: &bench.member,
            engine,
            user: database::POSTGRES_ADMIN,
            password: &administrator_password,
            port,
        };
        let native_admin = Admin {
            container: &bench.native,
            engine,
            user: NATIVE_ADMINISTRATOR,
            password: "",
            port,
        };
        member_admin.wait_ready().await;
        native_admin.wait_ready().await;
        database::reconcile(&bench, &bench.member, &db)
            .await
            .unwrap_or_else(|e| panic!("{major}: the member's identity: {e}"));

        // The target already holds data of its own, which a refusal keeps:
        // the reconciliation created its database, the native side gets one.
        let created = native_admin
            .run(None, &format!("CREATE DATABASE \"{database}\";"))
            .await;
        assert!(created.success(), "{major}: {}", created.stderr);
        for (admin, table_sql) in [
            (
                &member_admin,
                "CREATE TABLE kept (id int PRIMARY KEY, label text);\nINSERT INTO kept VALUES (1, \
                 'pod');",
            ),
            (
                &native_admin,
                "CREATE TABLE durable (id int PRIMARY KEY, label text);\nINSERT INTO durable \
                 VALUES (1, 'native'), (2, 'data');",
            ),
        ] {
            let filled = admin.run(Some(database), table_sql).await;
            assert!(filled.success(), "{major}: {}", filled.stderr);
        }
        let kept = member_admin.fingerprint(database, "kept").await;

        let member = DatabaseMember {
            slug: &slug,
            volume_key: "test",
            engine,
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
            member_start_timeout: MEMBER_START_TIMEOUT,
            project_id: "test",
        };

        // A fresh database carries `plpgsql` alone, which no superuser has
        // to create, and the preamble's command tags stay off the output.
        let fresh = exec_in(
            &bench.member,
            &postgres_extensions_probe(&into_container).unwrap(),
        )
        .await;
        assert!(fresh.success(), "{major}: the probe runs: {}", fresh.stderr);
        assert_eq!(fresh.stdout, "", "{major}: a fresh database names nothing");

        let installed = native_admin
            .run(
                Some(database),
                "CREATE EXTENSION pg_stat_statements;\nCREATE EXTENSION pgcrypto;",
            )
            .await;
        assert!(installed.success(), "{major}: {}", installed.stderr);
        let failure = copy_database(&bench, &into_container, &silent_emitter())
            .await
            .expect_err("the copy is refused");
        let ServiceError::UntrustedPostgresExtensions { name, extensions } = &failure else {
            panic!("{major}: {failure}");
        };
        assert_eq!(name, &slug);
        assert_eq!(
            extensions,
            &["pg_stat_statements"],
            "{major}: a trusted extension is not named"
        );
        assert_eq!(
            member_admin.fingerprint(database, "kept").await,
            kept,
            "{major}: the target keeps its tables"
        );
        assert!(!backups.exists(), "{major}: no backup was taken");

        // Once the extension is dropped, trusted ones cross with the data.
        let dropped = native_admin
            .run(
                Some(database),
                "DROP EXTENSION pg_stat_statements;\nCREATE EXTENSION citext;",
            )
            .await;
        assert!(dropped.success(), "{major}: {}", dropped.stderr);
        copy_database(&bench, &into_container, &silent_emitter())
            .await
            .unwrap_or_else(|e| panic!("{major}: the data crosses: {e}"));
        assert_eq!(
            member_admin.fingerprint(database, "durable").await,
            native_admin.fingerprint(database, "durable").await,
            "{major}: the member holds exactly what the native instance held"
        );
        let carried = member_admin
            .run(
                Some(database),
                "SELECT string_agg(extname, ' ' ORDER BY extname) FROM pg_extension;",
            )
            .await;
        assert_eq!(
            carried.stdout.trim(),
            "citext pgcrypto plpgsql",
            "{major}: {}",
            carried.stderr
        );

        // An installed extension whose files a package change removed has
        // no metadata to say it is safe: the copy is refused, unnamed.
        let created = native_admin
            .run(Some(database), "CREATE EXTENSION pg_trgm;")
            .await;
        assert!(created.success(), "{major}: {}", created.stderr);
        let mut removal = Script::new();
        removal.line("rm \"$(pg_config --sharedir)\"/extension/pg_trgm.control");
        let removed = exec_in(&bench.native, &removal).await;
        assert!(removed.success(), "{major}: {}", removed.stderr);
        let copied = member_admin.fingerprint(database, "durable").await;
        let failure = copy_database(&bench, &into_container, &silent_emitter())
            .await
            .expect_err("the copy is refused");
        let ServiceError::DataCopyFailed { detail, .. } = &failure else {
            panic!("{major}: {failure}");
        };
        assert!(
            detail.contains("cannot bring into the pod") && !detail.contains("pg_trgm"),
            "{major}: {detail}"
        );
        assert_eq!(
            member_admin.fingerprint(database, "durable").await,
            copied,
            "{major}: the target keeps what the last copy brought"
        );
    }
}
