//! Resolution of the per-project pod specs the Container mode deposits.
//!
//! The emitter (`domain::units::catalog`) wants plain data; this module
//! resolves it from the database and the host-side reference copies: the
//! slug from the hostname of the project's local URL, the `default` PHP
//! sentinel to the concrete default version, the published port through
//! `ensure_container_port` (allocated on first switch, reused for life,
//! ADR 0014), and the desired state from the `[Install]` section of the
//! reference copy of the deposited pod file (ADR 0017).

mod cleanup;
mod environment;
mod identity;
mod inventory;
mod members;
mod native;
mod orphans;
mod pod;
mod reconciliation;
mod residue;
mod resolution;
mod state;
mod tombstones;

pub use cleanup::*;
pub(super) use environment::seed_compiled_env;
use environment::*;
pub use identity::*;
pub use inventory::*;
pub(crate) use members::*;
pub use native::*;
pub use orphans::*;
use pod::*;
pub use reconciliation::*;
pub(crate) use residue::*;
pub use resolution::*;
pub use state::*;
pub use tombstones::*;

use std::path::{Path, PathBuf};

use serde::Serialize;
use sqlx::SqlitePool;

use crate::domain::projects::container_port::ensure_container_port;
use crate::domain::projects::model::VERSION_DEFAULT;
use crate::domain::projects::repository::SqliteProjectRepository;
use crate::domain::projects::{DevMode, Project};
use crate::domain::services::core::ServiceId;
use crate::domain::services::core::ports::{self as core_ports, ServicePorts};
use crate::domain::services::datastore::model::ServiceVersion;
use crate::domain::services::datastore::repository as datastore_repo;
use crate::domain::services::error::{Result, ServiceError};
use crate::domain::services::mode::engine::Platform;
use crate::domain::services::mode::env_services;
use crate::domain::services::mode::member_owed::{self, SharedMember};
use crate::domain::services::mode::native_link::{
    cache_service_type, database_major, database_service_type, resolve_cache, shared_member,
};
use crate::domain::services::mode::native_plan::{NativeBuilds, NeighbourDatabase, SharedUse};
use crate::domain::services::php::config as php_config;
use crate::domain::services::php::model::PhpConfig;
use crate::domain::services::php::repository as php_repo;
use crate::domain::units::catalog::{
    self, CacheEngine, DatabaseEngine, ProjectCache, ProjectDatabase, ProjectGarage,
    ProjectPodSpec, ProjectTypesense, SharedEndpoint, SharedReverb,
};
use crate::domain::units::model::{PinnedImage, Unit};
use crate::domain::units::quadlet::{self, Quadlet};

/// One project as the Container mode runs it, every database and reference
/// state already resolved into plain data.
#[derive(Debug)]
pub struct ProjectPod {
    /// Database id of the project this pod runs: the per-project
    /// reconciliation bookkeeping is keyed by it (review of PR #63).
    pub project_id: String,
    /// Shell-safe hostname slug, from the project's local URL.
    pub slug: String,
    /// Absolute path of the project tree on the host.
    pub path: PathBuf,
    /// Project and document root in the container engine's filesystem.
    pub mount: ProjectMount,
    pub server: crate::domain::projects::server::ProjectServer,
    /// User PHP settings of that version, read from the native php.ini at
    /// resolution time (issue #56); defaults when no php.ini exists.
    pub php_config: PhpConfig,
    /// Application image pinned for this server, its existence was checked
    /// during resolution, so the emitter can never come back empty.
    pub image: PinnedImage,
    /// Host loopback port the pod publishes (ADR 0014).
    pub container_port: u16,
    /// Whether the project is switched on (ADR 0017).
    pub enabled: bool,
    /// Whether the project opted into Laravel Octane (ADR 0014): the PHP
    /// member then runs `octane:start`, and the native watcher drives
    /// `octane:reload` on saves (ADR 0018).
    pub octane: bool,
    /// Whether this OFF resolution replays a failed explicit OFF gesture:
    /// the durable flag said OFF while the surviving copy still said ON.
    /// The bulk paths must then STOP an active pod, the missing half of
    /// the original gesture, where an ordinary switched-off pod observed
    /// active is only try-restarted (review of PR #63).
    pub replayed_off: bool,
    /// Persistent identity of the project's data volumes, derived from its
    /// database id: a later project reusing a deleted project's slug must
    /// never mount the retained volumes (ADR 0017).
    pub volume_key: String,
    /// Database member, derived from the project's `.env` (issue #48).
    pub database: Option<ProjectDatabase>,
    /// The Laravel connection the database member serves, which names the
    /// schema dump loaded into it while it has no table (issue #153).
    pub schema_connection: Option<String>,
    /// Cache member, derived from the project's `.env`; the Redis/Valkey
    /// flavour follows the installed native cache.
    pub cache: Option<ProjectCache>,
    /// Whether the project indexes on the machine's own Typesense
    /// (issue #138).
    pub typesense: bool,
    /// The Typesense member, where the platform has no native Typesense
    /// (issue #230).
    pub typesense_member: Option<ProjectTypesense>,
    /// The S3 endpoint the project's `.env` puts on the host loopback.
    pub s3_endpoint: Option<SharedEndpoint>,
    /// The Garage member, where the platform has no native Garage
    /// (issue #230).
    pub garage_member: Option<ProjectGarage>,
    /// The address the member joins the shared native Reverb on.
    pub reverb: Option<SharedReverb>,
}

impl ProjectPod {
    /// The emitter's view of this project, on the platform this binary
    /// runs on.
    pub fn spec(&self) -> ProjectPodSpec<'_> {
        self.spec_on(Platform::current())
    }

    /// The emitter's view of this project on `platform`, which decides what
    /// the pod owes to its host: the gateway to the shared services, the
    /// user of the PHP member and the relabel of the project mount.
    /// The mount paths were resolved with the project.
    fn spec_on(&self, platform: Platform) -> ProjectPodSpec<'_> {
        ProjectPodSpec {
            slug: &self.slug,
            path: &self.mount.path,
            webroot: &self.mount.webroot,
            server: self.server,
            application_image: self.image.clone(),
            php_config: self.php_config,
            container_port: self.container_port,
            enabled: self.enabled,
            octane: self.octane,
            volume_key: &self.volume_key,
            host: platform.pod_host(),
            database: self.database.as_ref(),
            cache: self.cache.as_ref(),
            typesense: self.typesense,
            typesense_member: self.typesense_member.as_ref(),
            s3_endpoint: self.s3_endpoint.as_ref(),
            garage_member: self.garage_member.as_ref(),
            reverb: self.reverb.as_ref(),
        }
    }

    /// The Units of this project, pod first (see [`catalog::project_units`]).
    pub fn units(&self) -> Vec<Unit> {
        catalog::project_units(&self.spec())
    }

    /// The systemd service of this project's pod, the one the switch starts
    /// explicitly when the project is switched on.
    pub fn pod_service(&self) -> String {
        catalog::project_pod(&self.spec()).service_name()
    }

    /// The pod Unit alone, for observing this project's service.
    pub fn pod_unit(&self) -> Unit {
        catalog::project_pod(&self.spec()).into()
    }

    /// How long `member` may take to start, read where systemd reads it:
    /// the `TimeoutStartSec=` its own Unit writes. Whoever waits for the
    /// member waits no longer than systemd lets it start. A pod without
    /// that member, or a Unit that writes no timeout, waits for nothing.
    pub fn member_start_timeout(&self, member: super::copy_due::CopyMember) -> std::time::Duration {
        use super::copy_due::CopyMember;
        let spec = self.spec();
        let units = match member {
            CopyMember::Database => catalog::project_database(&spec),
            CopyMember::Cache => catalog::project_cache(&spec),
        };
        units
            .and_then(|(_, unit)| unit.start_timeout_seconds)
            .map(|seconds| std::time::Duration::from_secs(seconds.into()))
            .unwrap_or_default()
    }

    /// How long the Garage member may take to start, read like
    /// [`Self::member_start_timeout`] where systemd reads it. Zero for a pod
    /// without that member.
    pub fn garage_start_timeout(&self) -> std::time::Duration {
        catalog::project_garage(&self.spec())
            .and_then(|(_, unit)| unit.start_timeout_seconds)
            .map(|seconds| std::time::Duration::from_secs(seconds.into()))
            .unwrap_or_default()
    }

    /// The data volume of each member this pod carries a project's data
    /// in, which is what a copy-due token is named after.
    pub fn data_volumes(&self) -> Vec<(super::copy_due::CopyMember, String)> {
        use super::copy_due::CopyMember;
        let spec = self.spec();
        [
            (CopyMember::Database, catalog::project_database(&spec)),
            (CopyMember::Cache, catalog::project_cache(&spec)),
        ]
        .into_iter()
        .filter_map(|(member, units)| units.map(|(volume, _)| (member, volume.name)))
        .collect()
    }
}

/// The outcome of a bulk resolution: the pods that resolved, and the
/// projects whose own spec refused. A refusal is kept under its project id
/// instead of failing the whole loop (ADR 0025): a project whose PHP
/// version has no FrankenPHP image is refused alone, and every other pod
/// still runs.
pub struct ResolvedPods {
    pub pods: Vec<ProjectPod>,
    pub refused: Vec<(String, ServiceError)>,
}

/// Everything a native switch plan is computed from, read for one project.
pub struct ProjectNativeInputs {
    /// Absolute path of the project tree, where the `.env` the plan writes
    /// lives.
    pub project_path: PathBuf,
    /// Database id of the project, which the copy's progress events name.
    pub project_id: String,
    /// Shell-safe hostname slug, which names the project's members and the
    /// reference copies the data copy reads its administrator from.
    pub slug: String,
    /// Persistent identity of the project's data volumes.
    pub volume_key: String,
    pub derived: env_services::DerivedServices,
    /// The project's PHP version, or the default marker when it follows the
    /// default native version.
    pub php_version: String,
    pub installed: Vec<ServiceVersion>,
    pub deposited_database: Option<(DatabaseEngine, String)>,
    pub deposited_cache: Option<(CacheEngine, String)>,
    /// The members still owed the project's data: their native instance is
    /// the only truth, and nothing of them comes back (ADR 0025).
    pub copy_due: super::copy_due::CopyDue,
    /// The databases the other native projects address.
    pub neighbours: Vec<NeighbourDatabase>,
}

/// Database state read at most once per resolution, whichever project first
/// needs it: the default PHP version and the installed native services.
#[derive(Default)]
struct SharedResolution {
    default_php: Option<String>,
    installed_services: Option<Vec<ServiceVersion>>,
    shared_ports: Option<ServicePorts>,
}

/// The per-project half of the resolution, shared by the bulk and single
/// entry points: PHP version and image, published port, `.env` derivation
/// and volume key. The desired state is the caller's business.
/// The identity half of a pod resolution, decided by the caller before the
/// spec is read: who the pod is, and the desired state the deposit will
/// render.
struct PodIdentity {
    slug: String,
    volume_key: String,
    enabled: bool,
    replayed_off: bool,
    /// The cache engine the developer chose at a container creation, carried
    /// only by that birth gesture: it settles the engine of the first
    /// deposit, which every later resolution reads back (ADR 0025).
    born_cache: Option<CacheEngine>,
    /// The native builds the platform serves for Typesense and Garage, as
    /// the caller read them: they settle whether the pod carries a member
    /// for a service it has no deposited member of (ADR 0025).
    native_builds: NativeBuilds,
}

#[derive(Debug)]
pub struct ProjectMount {
    path: String,
    webroot: String,
}

impl ProjectMount {
    pub(super) fn resolve(platform: Platform, path: &Path, webroot: &Path) -> Result<Self> {
        Ok(Self {
            path: platform.machine_path(path)?,
            webroot: platform.machine_path(webroot)?,
        })
    }
}

/// What a project's page reads of its own deposit (ADR 0017).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ProjectPodState {
    /// Whether the deposited pod file carries its `[Install]` section, so
    /// systemd brings the pod back at every Machine boot.
    pub switched_on: bool,
    /// The identity the copy is pinned to (`# FadogenProject=`): the value
    /// every Unit of this project carries in the global observation.
    pub identity: String,
    /// The members still owed the project's data, their copy-due token
    /// standing: the page warns, and offers the gesture that copies
    /// (ADR 0025).
    pub copy_due: super::copy_due::CopyDue,
    /// Whether the project's tree carries the Laravel schema dump Fadogen
    /// loads into an empty database: `migrate:fresh`, and `db:wipe` then
    /// `migrate`, cannot reload it from the PHP member, which has no
    /// database client, so the page says how to get it back (issue #153).
    pub carries_schema_dump: bool,
    /// Only a running compiled application has a separate listener check.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub application_ready: Option<bool>,
}

/// Persists the project's birth flag from an explicit gesture: the flag
/// governs how the bulk resolution births a COPY-LESS project, and an
/// explicit gesture is the freshest statement of that intent, made
/// durable under the mode switch lock before any remote mutation, so a
/// gesture failing anywhere past this point still leaves the copy-less
/// project resolving exactly as the user asked, never from a stale
/// creation-time snapshot (review of PR #63).
pub struct BirthWrite {
    /// The revision THIS write produced: a later read showing another
    /// revision proves a newer explicit gesture wrote in between, a
    /// boolean alone cannot tell two same-valued gestures apart (review
    /// of PR #63).
    pub revision: i64,
}

/// Whether a Unit file stem read from the reference dir may travel to the
/// remote shell: Fadogen only ever writes lowercase alphanumeric plus hyphens,
/// and service names derived from a stem end up unquoted on `systemctl`
/// command lines, a foreign file must be ignored, never forwarded.
use catalog::valid_project_slug as is_shell_safe_stem;

/// What the reference copies hold for projects no longer in the database:
/// the Unit files to remove, and the host-side applied markers to clean.
pub struct OrphanUnits {
    /// Units in removal order, per slug: pod first, then volumes, then
    /// containers, the removal stops in reverse, members before their pod.
    pub units: Vec<Unit>,
    /// Applied-marker files of the orphan slugs (host-side only, nothing is
    /// deposited under these names).
    pub markers: Vec<PathBuf>,
}

#[cfg(test)]
mod tests;
