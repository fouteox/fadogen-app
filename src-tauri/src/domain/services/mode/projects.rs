//! Resolution of the per-project pod specs the Container mode deposits.
//!
//! The emitter (`domain::units::catalog`) wants plain data; this module
//! resolves it from the database and the host-side reference copies: the
//! slug from the hostname of the project's local URL, the `default` PHP
//! sentinel to the concrete default version, the published port through
//! `ensure_container_port` (allocated on first switch, reused for life,
//! ADR 0014), and the desired state from the `[Install]` section of the
//! reference copy of the deposited pod file (ADR 0017).

use std::path::{Path, PathBuf};

use serde::Serialize;
use sqlx::SqlitePool;

use crate::domain::projects::container_port::ensure_container_port;
use crate::domain::projects::model::VERSION_DEFAULT;
use crate::domain::projects::repository::SqliteProjectRepository;
use crate::domain::projects::{DevMode, Project, ProjectRuntime};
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
use crate::domain::services::mode::native_plan::{NativeBuilds, SharedUse};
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
    pub runtime: ProjectRuntime,
    /// Database id of the project this pod runs: the per-project
    /// reconciliation bookkeeping is keyed by it (review of PR #63).
    pub project_id: String,
    /// Shell-safe hostname slug, from the project's local URL.
    pub slug: String,
    /// Absolute path of the project tree on the host.
    pub path: PathBuf,
    /// Classic-mode document root resolved from the host project tree.
    pub webroot: PathBuf,
    /// Concrete PHP minor version, the `default` sentinel resolved.
    pub php_version: String,
    /// User PHP settings of that version, read from the native php.ini at
    /// resolution time (issue #56); defaults when no php.ini exists.
    pub php_config: PhpConfig,
    /// Application image pinned for this runtime; its existence was checked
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
    /// user of the PHP member, the relabel of the project mount and the
    /// name of the project tree where the Engine runs.
    fn spec_on(&self, platform: Platform) -> ProjectPodSpec<'_> {
        ProjectPodSpec {
            slug: &self.slug,
            path: &self.path,
            webroot: &self.webroot,
            runtime: self.runtime,
            php_version: &self.php_version,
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
            .expect("resolution already checked the application image and mount")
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

/// Resolves the pods the local stack owes into the specs the deposit
/// renders. Allocates and persists a published port for projects that never
/// had one (ADR 0014).
///
/// Only the Container-mode projects are covered (ADR 0025): the desired
/// state comes from the host reference copy of the pod file when one exists
/// (its `[Install]` section is the source of truth, ADR 0017), arbitrated
/// against the durable birth flag.
///
/// A project that never deposited anything is skipped unless its row carries
/// a birth intent or a stop-pending token: the desired state of a
/// never-deposited pod comes from a user gesture, not from launching the app
/// (ADR 0017).
pub async fn resolve_project_pods(
    pool: &SqlitePool,
    reference_dir: &Path,
    php_settings_root: &Path,
) -> Result<ResolvedPods> {
    let repo = SqliteProjectRepository::new(pool.clone());
    let projects = repo
        .get_all()
        .await
        .map_err(|e| ServiceError::InvalidInput(e.to_string()))?;

    let mut shared = SharedResolution::default();
    let mut pods = Vec::with_capacity(projects.len());
    let mut refused = Vec::new();
    for project in projects {
        // A missing tree is a stale row, not a blocker: the probe would
        // otherwise recreate the directory through the bind mount. Caddy
        // applies the same tolerance.
        if !Path::new(&project.path).exists() {
            log::warn!(
                "[Mode] Project {} has no tree at {}, its pod is skipped",
                project.name,
                project.path
            );
            continue;
        }
        let id = project.id.clone();
        let name = project.name.clone();
        match resolve_listed_project(
            pool,
            &repo,
            project,
            php_settings_root,
            reference_dir,
            &mut shared,
        )
        .await
        {
            Ok(Some(pod)) => pods.push(pod),
            Ok(None) => {}
            // Refused alone: the failure is recorded under ITS project and
            // every other pod is still resolved and driven (ADR 0025).
            Err(failure) => {
                log::warn!("[Mode] Project {name} is refused alone: {failure}");
                refused.push((id, failure));
            }
        }
    }
    Ok(ResolvedPods { pods, refused })
}

/// One project of the bulk resolution: `None` when nothing is owed for it.
async fn resolve_listed_project(
    pool: &SqlitePool,
    repo: &SqliteProjectRepository,
    project: Project,
    php_settings_root: &Path,
    reference_dir: &Path,
    shared: &mut SharedResolution,
) -> Result<Option<ProjectPod>> {
    let slug = slug_from_local_url(&project)?;
    let key = volume_key(&project.id).ok_or_else(|| {
        ServiceError::InvalidInput(format!(
            "project {} has an unusable id: {}",
            project.name, project.id
        ))
    })?;
    let desired = desired_state(reference_dir, &slug, &key)?;
    let stop_pending = stop_pending(reference_dir, &slug).map_err(|e| {
        ServiceError::InitFailed(format!("unreadable stop-pending token of {slug}: {e}"))
    })?;

    // Only a container project is owed anything here (ADR 0025): a project
    // becomes native only once its pod is verifiably off, so a native row can
    // never name a pod this pass would have to drive.
    if project.mode == DevMode::Native {
        return Ok(None);
    }

    // A copy-less project with a recorded born-on intent IS a pending first
    // deposit: its birth gesture failed before any copy landed and the
    // in-memory error died with the process, the rollout must deposit it,
    // not skip it (review of PR #63). A copy-less project with a
    // stop-pending token is a degraded OFF whose blind removal failed: its
    // remote pod can still be running and enabled, and the rollout must
    // finish that stop instead of skipping the project (review of PR #63).
    if desired.is_none() && !project.container_born_on && !stop_pending {
        return Ok(None);
    }
    // First deposit: a project created through Fadogen in Container mode is
    // born switched on, the intent lives in the row and survives any failed
    // birth gesture (review of PR #63). A copy DIVERGING from the flag after
    // at least one explicit gesture means the latest gesture failed past its
    // durable intent (the flag is written first, the copy only advances on
    // success): the intent is honored over the surviving opposite-valued
    // copy, or a full retry would silently resurrect the pre-gesture state
    // (review of PR #63). With no gesture ever recorded (revision 0), the
    // copy stays authoritative.
    let (enabled, replayed_off) = match desired {
        Some(recorded) if recorded != project.container_born_on => {
            // An indeterminate revision read must not pass for "no gesture
            // ever": redepositing the old recorded state on a transient
            // failure would silently drop the latest toggle intent while the
            // retry reports clean (review of PR #63).
            let (_, revision) = repo
                .birth_state(&project.id)
                .await
                .map_err(|e| ServiceError::InvalidInput(e.to_string()))?;
            let enabled = arbitrate_desired(recorded, project.container_born_on, revision);
            // The flag won an OFF over an ON copy: the original OFF gesture
            // failed before its stop, and this pass must finish it (review
            // of PR #63).
            (enabled, recorded && !enabled)
        }
        // Copy and flag agree, but a stop-pending token remembers an OFF
        // whose stop (and both reversions) failed: this pass must still
        // finish that stop (review of PR #63).
        Some(recorded) => (recorded, !recorded && stop_pending),
        // Copy-less: the durable flag is the latest intent, and a copy-less
        // OFF with a stop-pending token needs a STOP, not the try-restart a
        // plain OFF deposit gets (review of PR #63).
        None => (
            project.container_born_on,
            !project.container_born_on && stop_pending,
        ),
    };
    Ok(Some(
        resolve_pod(
            pool,
            repo,
            &project,
            php_settings_root,
            reference_dir,
            PodIdentity {
                slug,
                volume_key: key,
                enabled,
                replayed_off,
                // A bulk resolution is never a birth: the deposited copy of
                // a born project already records its engine.
                born_cache: None,
                // Nor does it ever ask the network: a member already
                // deposited stays, and only a project gesture adds one
                // (ADR 0025).
                native_builds: NativeBuilds::all_served(),
            },
            shared,
        )
        .await?,
    ))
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
}

/// Reads what a native switch plan needs about one project, WITHOUT
/// resolving its pod: a plan is a read-only question, while a resolution
/// allocates a published port, reads the native php.ini and refuses a
/// project whose PHP version has no image. The rules the plan then applies
/// are the same the resolution applies (`native_link`), fed from here.
pub async fn native_plan_inputs(
    pool: &SqlitePool,
    reference_dir: &Path,
    project_id: &str,
) -> Result<ProjectNativeInputs> {
    let project = SqliteProjectRepository::new(pool.clone())
        .get_by_id(project_id)
        .await
        .map_err(|e| ServiceError::InvalidInput(e.to_string()))?;
    if !project.runtime.is_php() {
        return Err(ServiceError::InvalidInput(
            "Laravel Rust and Go require Container mode".into(),
        ));
    }
    let slug = slug_from_local_url(&project)?;
    let volume_key = volume_key(project_id).ok_or_else(|| {
        ServiceError::InvalidInput(format!("project {project_id} has an unusable id"))
    })?;
    Ok(ProjectNativeInputs {
        project_path: PathBuf::from(&project.path),
        project_id: project_id.to_string(),
        copy_due: super::copy_due::of_project(reference_dir, &slug, &volume_key)?,
        volume_key,
        slug: slug.clone(),
        derived: derive_services_from_env(&project)?,
        php_version: project.php_version,
        installed: datastore_repo::get_all_services(pool)
            .await
            .map_err(|e| ServiceError::InvalidInput(e.to_string()))?,
        deposited_database: deposited_database_member(reference_dir, &slug)?,
        deposited_cache: deposited_cache_member(reference_dir, &slug)?,
    })
}

/// Resolves one project into its pod spec, the desired state forced to
/// `enabled`: the toggle IS the desired-state gesture (ADR 0017), so the
/// reference copy is not consulted. Unlike the bulk resolution, a missing
/// tree is an error, the gesture targets that very project, and skipping it
/// would silently do nothing.
pub async fn resolve_project_pod(
    pool: &SqlitePool,
    php_settings_root: &Path,
    reference_dir: &Path,
    project_id: &str,
    enabled: bool,
    born_cache: Option<CacheEngine>,
    native_builds: NativeBuilds,
) -> Result<ProjectPod> {
    let repo = SqliteProjectRepository::new(pool.clone());
    let project = repo
        .get_by_id(project_id)
        .await
        .map_err(|e| ServiceError::InvalidInput(e.to_string()))?;
    if !Path::new(&project.path).exists() {
        return Err(ServiceError::InvalidInput(format!(
            "project {} has no tree at {}",
            project.name, project.path
        )));
    }
    let slug = slug_from_local_url(&project)?;
    let key = volume_key(&project.id).ok_or_else(|| {
        ServiceError::InvalidInput(format!(
            "project {} has an unusable id: {}",
            project.name, project.id
        ))
    })?;
    let mut shared = SharedResolution::default();
    resolve_pod(
        pool,
        &repo,
        &project,
        php_settings_root,
        reference_dir,
        PodIdentity {
            slug,
            volume_key: key,
            enabled,
            replayed_off: false,
            born_cache,
            native_builds,
        },
        &mut shared,
    )
    .await
}

/// Database state read at most once per resolution, whichever project first
/// needs it: the default PHP version and the installed native services.
#[derive(Default)]
struct SharedResolution {
    default_php: Option<String>,
    installed_services: Option<Vec<ServiceVersion>>,
    shared_ports: Option<ServicePorts>,
}

/// The installed native services, read once per resolution and only when a
/// project actually has a stateful member: with none, an unreadable service
/// row cannot affect the resolution.
async fn installed_services<'a>(
    pool: &SqlitePool,
    cached: &'a mut Option<Vec<ServiceVersion>>,
) -> Result<&'a [ServiceVersion]> {
    if cached.is_none() {
        *cached = Some(
            datastore_repo::get_all_services(pool)
                .await
                .map_err(|e| ServiceError::InvalidInput(e.to_string()))?,
        );
    }
    Ok(cached.as_deref().expect("just read"))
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

async fn resolve_pod(
    pool: &SqlitePool,
    repo: &SqliteProjectRepository,
    project: &Project,
    php_settings_root: &Path,
    reference_dir: &Path,
    identity: PodIdentity,
    shared: &mut SharedResolution,
) -> Result<ProjectPod> {
    let PodIdentity {
        slug,
        volume_key,
        enabled,
        replayed_off,
        born_cache,
        native_builds,
    } = identity;
    let (path, webroot) = named_tree(Platform::current(), Path::new(&project.path))?;
    let runtime = project.runtime;
    if runtime == ProjectRuntime::Ambiguous {
        return Err(ServiceError::InvalidInput(format!(
            "project {} declares both Laravel Rust and Laravel Go",
            project.name
        )));
    }
    let (php_version, php_settings) = if runtime.is_php() {
        // A checkout can disappear briefly during a branch change. Do not
        // serve its sources through PHP or remove its compiled app member.
        if reference_dir
            .join(catalog::project_build_file_name(&slug, &volume_key))
            .try_exists()?
            && !path.join("composer.json").is_file()
            && !webroot.join("index.php").is_file()
        {
            return Err(ServiceError::InvalidInput(format!(
                "project {} lost its Laravel Rust or Go manifest",
                project.name
            )));
        }
        let version = resolve_php_version(pool, project, &mut shared.default_php).await?;
        let settings = php_config::parse_php_config_in(php_settings_root, &version)?;
        (version, settings)
    } else {
        (String::new(), PhpConfig::default())
    };
    let Some(image) = catalog::application_image(runtime, &php_version) else {
        return Err(ServiceError::NoFrankenphpImage {
            name: project.name.clone(),
            version: php_version,
        });
    };
    let container_port = ensure_container_port(repo, &project.id).await?;
    let derived = derive_services_from_env(project)?;
    // Read before the derivation is taken apart below.
    let (uses_typesense, uses_garage) = (
        derived.shared.uses_fadogen_typesense(),
        derived.shared.uses_fadogen_garage(),
    );
    let schema_connection = derived
        .database
        .as_ref()
        .and_then(|database| database.schema_connection.clone());
    let database = match derived.database {
        Some(derived_database) => Some(
            resolve_database(
                pool,
                shared,
                reference_dir,
                &slug,
                &volume_key,
                &project.name,
                derived_database,
            )
            .await?,
        ),
        None => None,
    };
    let reverb = match derived.shared.reverb {
        // The `.env` addresses the Proxy local, which the pod cannot use:
        // the member joins the native server itself, so its own port is
        // read here and the TLS the Proxy adds falls away with it.
        Some(env_services::DerivedReverb::ProxyHost) => {
            shared_service_ports(pool, &mut shared.shared_ports)
                .await
                .reverb
                .map(|port| SharedReverb {
                    port,
                    scheme: "http".to_string(),
                })
        }
        // Already the native address: only its host moves.
        Some(env_services::DerivedReverb::Loopback(reverb)) => Some(reverb),
        None => None,
    };
    let cache = match derived.cache {
        Some(derived_cache) => Some(
            resolve_cache_member(
                pool,
                shared,
                reference_dir,
                &slug,
                &project.name,
                derived_cache,
                born_cache,
            )
            .await?,
        ),
        None => None,
    };
    // Typesense and Garage are members only where the platform has no
    // native build to join on the gateway, and a member already deposited
    // stays whatever the fact says (ADR 0025).
    let typesense_deposited = member_is_decided(
        reference_dir,
        &slug,
        &volume_key,
        SharedMember::Typesense,
        uses_typesense,
    )?;
    // The port is derived with the use itself: no use, no port, no member.
    let typesense_member = derived
        .shared
        .typesense_port
        .filter(|_| shared_member(uses_typesense, typesense_deposited, native_builds.typesense))
        .map(|port| ProjectTypesense {
            image: catalog::typesense_image(),
            port,
        });
    let garage_member = shared_member(
        uses_garage,
        member_is_decided(
            reference_dir,
            &slug,
            &volume_key,
            SharedMember::Garage,
            uses_garage,
        )?,
        native_builds.garage,
    )
    .then(|| ProjectGarage {
        image: catalog::garage_image(),
        bucket: derived.shared.s3_bucket.clone(),
    });
    refuse_a_member_port_conflict(
        &project.name,
        runtime,
        database.as_ref(),
        cache.as_ref(),
        typesense_member.as_ref(),
        garage_member.as_ref(),
    )?;
    Ok(ProjectPod {
        runtime,
        project_id: project.id.clone(),
        replayed_off,
        slug,
        path,
        webroot,
        php_version,
        php_config: php_settings,
        image,
        container_port,
        enabled,
        octane: runtime.is_php() && project.octane,
        volume_key,
        database,
        schema_connection: schema_connection.filter(|_| runtime.is_php()),
        cache,
        typesense: derived.shared.typesense,
        typesense_member,
        s3_endpoint: derived.shared.s3_endpoint,
        garage_member,
        reverb,
    })
}

/// Refuses a pod in which a member binds a port another member already
/// binds: they share one network namespace (ADR 0013), so one of the two
/// would never start and every pass would fail the same way. Most of these
/// ports come from the `.env`, written for native services that each bind
/// the host on their own, so any pod can clash: a `DB_PORT=8080` lands on
/// the application port.
fn refuse_a_member_port_conflict(
    project_name: &str,
    runtime: ProjectRuntime,
    database: Option<&ProjectDatabase>,
    cache: Option<&ProjectCache>,
    typesense: Option<&ProjectTypesense>,
    garage: Option<&ProjectGarage>,
) -> Result<()> {
    let mut bound: Vec<(&str, u16)> = vec![(
        if runtime.is_php() { "PHP" } else { "Laravel" },
        catalog::APPLICATION_HTTP_PORT,
    )];
    bound.extend(database.map(|database| ("database", database.port)));
    bound.extend(cache.map(|cache| ("cache", cache.port)));
    if let Some(typesense) = typesense {
        bound.push(("Typesense", typesense.port));
        bound.push(("Typesense peering", catalog::TYPESENSE_MEMBER_PEERING_PORT));
    }
    if garage.is_some() {
        bound.extend(catalog::GARAGE_MEMBER_PORTS.map(|port| ("Garage", port)));
    }
    for (index, (member, port)) in bound.iter().enumerate() {
        // Every entry is a listener of its own, two of one member
        // included: Typesense on its own peering port cannot start either.
        if let Some((other, _)) = bound[..index].iter().find(|(_, taken)| taken == port) {
            return Err(ServiceError::InvalidInput(format!(
                "project {project_name} cannot run in a pod: {member} and {other} would both \
                 listen on port {port} there, change one of them in the .env"
            )));
        }
    }
    Ok(())
}

/// Whether the pod's shared `member` is already decided: its reference copy
/// is deposited, or the birth gesture left the token saying the pod is owed
/// it, which is what a birth replayed by the launch pass still reads
/// (ADR 0025). The token has nothing left to say once the copy is deposited,
/// or once the `.env` stopped using the service, and is consumed here.
///
/// An unreadable copy or token is an error, never "not decided": reading it
/// as absent would drop a living member from its pod on a platform with no
/// native service to fall back on.
fn member_is_decided(
    reference_dir: &Path,
    slug: &str,
    volume_key: &str,
    member: SharedMember,
    uses: bool,
) -> Result<bool> {
    let file_name = match member {
        SharedMember::Typesense => catalog::project_typesense_file_name(slug),
        SharedMember::Garage => catalog::project_garage_file_name(slug),
    };
    let path = reference_dir.join(file_name);
    let unreadable = |e: std::io::Error| {
        ServiceError::InitFailed(format!(
            "unreadable member state of {}: {e}",
            path.display()
        ))
    };
    // A copy left under this slug by a deleted project decides nothing: the
    // foreign-identity sweep is about to remove it, and reading it as this
    // project's deposit would consume the token the launch pass may still
    // need. A member copy names the volumes of the project it belongs to,
    // slug and volume key, which is what tells the two apart.
    let own_volume = format!("fadogen-{slug}-{volume_key}-");
    let deposited = match std::fs::read_to_string(&path) {
        Ok(content) => content.lines().any(|line| {
            line.trim()
                .strip_prefix("Volume=")
                .is_some_and(|volume| volume.starts_with(&own_volume))
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => return Err(unreadable(e)),
    };
    if deposited || !uses {
        member_owed::clear(reference_dir, slug, volume_key, member).map_err(unreadable)?;
        return Ok(deposited);
    }
    member_owed::is_owed(reference_dir, slug, volume_key, member).map_err(unreadable)
}

/// Writes the token of every shared member the pod of a newborn project is
/// owed: a service its `.env` uses, with no member decided yet, that
/// `native_builds`, the answer its creation read, says the platform serves
/// no native build of. Written by the birth gesture before anything else,
/// so a birth replayed by the launch pass, which never asks the network,
/// still deposits the members the creation counted on (ADR 0025).
pub async fn mark_owed_members(
    pool: &SqlitePool,
    reference_dir: &Path,
    project_id: &str,
    native_builds: NativeBuilds,
) -> Result<()> {
    let asked = undeposited_shared_use(pool, reference_dir, project_id).await?;
    let owed = [
        (
            SharedMember::Typesense,
            asked.typesense && !native_builds.typesense,
        ),
        (SharedMember::Garage, asked.garage && !native_builds.garage),
    ];
    if owed.iter().all(|(_, owed)| !owed) {
        return Ok(());
    }
    let slug = project_slug(pool, project_id).await?;
    let key = volume_key(project_id).ok_or_else(|| {
        ServiceError::InvalidInput(format!("project {project_id} has an unusable id"))
    })?;
    for (member, _) in owed.into_iter().filter(|(_, owed)| *owed) {
        member_owed::mark(reference_dir, &slug, &key, member).map_err(|e| {
            ServiceError::InitFailed(format!(
                "the token of the {member:?} member {slug} is owed could not be written: {e}"
            ))
        })?;
    }
    Ok(())
}

/// The shared services a project's `.env` uses while its pod carries no
/// member for them yet: what a gesture has to ask the platform about before
/// it resolves the pod (ADR 0025). Read-only, and empty for a project whose
/// members are all deposited, which asks nothing.
pub async fn undeposited_shared_use(
    pool: &SqlitePool,
    reference_dir: &Path,
    project_id: &str,
) -> Result<SharedUse> {
    let project = SqliteProjectRepository::new(pool.clone())
        .get_by_id(project_id)
        .await
        .map_err(|e| ServiceError::InvalidInput(e.to_string()))?;
    let slug = slug_from_local_url(&project)?;
    let key = volume_key(project_id).ok_or_else(|| {
        ServiceError::InvalidInput(format!("project {project_id} has an unusable id"))
    })?;
    let derived = derive_services_from_env(&project)?;
    let (typesense, garage) = (
        derived.shared.uses_fadogen_typesense(),
        derived.shared.uses_fadogen_garage(),
    );
    Ok(SharedUse {
        typesense: typesense
            && !member_is_decided(
                reference_dir,
                &slug,
                &key,
                SharedMember::Typesense,
                typesense,
            )?,
        garage: garage
            && !member_is_decided(reference_dir, &slug, &key, SharedMember::Garage, garage)?,
    })
}

/// The tree of a project and its webroot, once `platform` is known to name
/// both where the Engine runs. A tree it cannot name refuses this project
/// alone, here, so the emitter and the write probe never meet one.
fn named_tree(platform: Platform, project_path: &Path) -> Result<(PathBuf, PathBuf)> {
    let webroot = resolve_webroot(project_path);
    platform.machine_path(project_path)?;
    platform.machine_path(&webroot)?;
    Ok((project_path.to_path_buf(), webroot))
}

/// The project's database member, its major settled by [`database_major`]:
/// that major settles the image, the volume name and the data mount
/// (ADR 0025), and one the catalog pins no image for refuses this project
/// alone rather than moving its rows to another volume.
async fn resolve_database(
    pool: &SqlitePool,
    shared: &mut SharedResolution,
    reference_dir: &Path,
    slug: &str,
    volume_key: &str,
    project_name: &str,
    derived: env_services::DerivedDatabase,
) -> Result<ProjectDatabase> {
    let deposited = deposited_database_member(reference_dir, slug)?;
    let services = installed_services(pool, &mut shared.installed_services).await?;
    let major = database_major(services, derived.engine, derived.port, deposited.as_ref());
    let Some(image) = catalog::database_image(derived.engine, &major) else {
        return Err(ServiceError::NoDatastoreImage {
            name: project_name.to_string(),
            service: database_service_type(derived.engine)
                .display_name()
                .to_string(),
            version: major,
        });
    };
    let database = ProjectDatabase {
        administrator_password: super::database::administrator_password(
            reference_dir,
            slug,
            volume_key,
            derived.engine,
            &major,
        )?,
        engine: derived.engine,
        image,
        port: derived.port,
        database: derived.database,
        username: derived.username,
        password: derived.password,
        options: derived.options,
        url_scheme: derived.url_scheme,
    };
    super::database::validate(&database)?;
    Ok(database)
}

/// The project's cache member, its engine settled by [`resolve_cache`].
async fn resolve_cache_member(
    pool: &SqlitePool,
    shared: &mut SharedResolution,
    reference_dir: &Path,
    slug: &str,
    project_name: &str,
    derived: env_services::DerivedCache,
    born: Option<CacheEngine>,
) -> Result<ProjectCache> {
    let deposited = deposited_cache_member(reference_dir, slug)?;
    let services = installed_services(pool, &mut shared.installed_services).await?;
    let (engine, major) = resolve_cache(services, derived.port, deposited.as_ref(), born);
    let Some(image) = catalog::cache_image(engine, &major) else {
        return Err(ServiceError::NoDatastoreImage {
            name: project_name.to_string(),
            service: cache_service_type(engine).display_name().to_string(),
            version: major,
        });
    };
    Ok(ProjectCache {
        engine,
        image,
        port: derived.port,
        username: derived.username,
        password: derived.password,
        redis_database: derived.redis_database,
        options: derived.options,
        prefixes: derived.prefixes,
    })
}

/// The cache engine and major the project's already deposited member
/// records. An
/// unreadable copy is an error, never "not deposited": reading it as absent
/// would silently move a living member to the other engine, and its volume
/// with it.
fn deposited_cache_member(
    reference_dir: &Path,
    slug: &str,
) -> Result<Option<(CacheEngine, String)>> {
    let path = reference_dir.join(catalog::project_cache_file_name(slug));
    match std::fs::read_to_string(&path) {
        Ok(content) => Ok(catalog::cache_member_of_deposit(&content)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(ServiceError::InitFailed(format!(
            "unreadable cache member copy {}: {e}",
            path.display()
        ))),
    }
}

/// The database engine and major the project's already deposited member
/// records, read exactly like the cache's: an unreadable copy is an error,
/// never "not deposited", the major it names is what decides whether the
/// project's data can cross at its switch (ADR 0025).
pub(crate) fn deposited_database_member(
    reference_dir: &Path,
    slug: &str,
) -> Result<Option<(DatabaseEngine, String)>> {
    let path = reference_dir.join(catalog::project_database_file_name(slug));
    match std::fs::read_to_string(&path) {
        Ok(content) => Ok(catalog::database_member_of_deposit(&content)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(ServiceError::InitFailed(format!(
            "unreadable database member copy {}: {e}",
            path.display()
        ))),
    }
}

/// The image's classic-mode root follows the host layout at each gesture.
/// Keep the same absolute path inside the project bind mount (ADR 0014).
fn resolve_webroot(project_path: &Path) -> PathBuf {
    let public = project_path.join("public");
    if public.is_dir() {
        public
    } else {
        project_path.to_path_buf()
    }
}

/// The short persistent identity a project's data volumes are keyed by: the
/// first eight alphanumeric characters of its database id, lowercased.
/// `None` when the id yields nothing usable, database content is data, and
/// an unusable id must surface instead of reaching the emitter's assertion.
pub(crate) fn volume_key(id: &str) -> Option<String> {
    let key: String = id
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .take(8)
        .collect();
    (!key.is_empty()).then_some(key)
}

/// Host file recording the configuration a project's pod was last known to
/// run, or to be stopped, with: the applied marker. Deliberately separate
/// from the deposited reference copies: those advancing only means the
/// files landed and systemd re-read them, not that the running containers
/// reloaded them.
fn applied_marker_path(reference_dir: &Path, slug: &str) -> PathBuf {
    reference_dir.join(format!("fadogen-{slug}.applied"))
}

/// The configuration text the applied marker records: every rendered Unit
/// of the pod, keyed by file name, then what the pod is initialized with
/// that no Unit renders. The bucket of a Garage member is one: a `.env`
/// that names another bucket changes no file, and a marker blind to it
/// would leave the project storing on a bucket nobody created. A pod
/// without that member records nothing more than its Units.
fn pod_configuration(pod: &ProjectPod) -> String {
    let mut configuration: String = pod
        .units()
        .iter()
        .map(|unit| format!("# {}\n{}", unit.file_name(), unit.render()))
        .collect();
    if let Some(bucket) = pod
        .garage_member
        .as_ref()
        .and_then(|garage| garage.bucket.as_deref())
    {
        configuration.push_str(&format!("# garage bucket\n{bucket}\n"));
    }
    configuration
}

/// The pods that may still run on an outdated configuration: their applied
/// marker is absent or records another rendering. The caller restarts the
/// running ones, `systemctl start` on an active service reloads nothing,
/// and [`mark_applied`] is what ends the retry: an observation or restart
/// failure leaves the marker behind, so the next launch tries again.
pub fn pods_needing_reconciliation<'a>(
    pods: &'a [ProjectPod],
    reference_dir: &Path,
) -> Vec<&'a ProjectPod> {
    pods.iter()
        .filter(|pod| {
            std::fs::read_to_string(applied_marker_path(reference_dir, &pod.slug))
                .map_or(true, |marker| marker != pod_configuration(pod))
                || super::database::needs_reconciliation(reference_dir, pod)
        })
        .collect()
}

/// What a launch drives on a pod needing reconciliation that its observed
/// state shows running or in flight.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StaleGesture {
    /// A switched-on pod is plainly restarted: reviving a failed one is the
    /// point.
    Restart,
    /// The missing stop of a failed explicit OFF gesture: stopped, never
    /// recycled.
    Stop,
    /// A switched-off pod's activity was a snapshot: `try-restart` recycles
    /// it only if it still runs, never reviving it against its desired
    /// state.
    TryRestart,
}

impl StaleGesture {
    /// Drives this gesture on the service of `pod`.
    pub async fn drive(
        self,
        podman: &impl crate::infra::podman::PodmanPort,
        pod: &ProjectPod,
    ) -> Result<()> {
        let service = pod.pod_service();
        let services = std::slice::from_ref(&service);
        match self {
            Self::Restart => super::units::restart_services(podman, services).await,
            Self::Stop => {
                super::units::stop_units_tolerant(podman, std::slice::from_ref(&pod.pod_unit()))
                    .await
            }
            Self::TryRestart => super::units::try_restart_services(podman, services).await,
        }
    }
}

/// The gesture a pod needing reconciliation gets from its observed systemd
/// state, `None` when it gets none. Anything but a dead state is running or
/// in flight: an `activating` cold boot may still finish from the old
/// generated definition, so it is recycled too. An enabled pod that FAILED
/// its systemd boot is restarted as well, the fresh deposit may be the fix,
/// and marking it applied without a restart would strand it down for good. A
/// stopped pod stays down: the app never starts a pod at launch (ADR 0017).
pub fn stale_gesture(pod: &ProjectPod, state: &str) -> Option<StaleGesture> {
    if state == "inactive" || (state == "failed" && !pod.enabled) {
        return None;
    }
    Some(if pod.enabled {
        StaleGesture::Restart
    } else if pod.replayed_off {
        StaleGesture::Stop
    } else {
        StaleGesture::TryRestart
    })
}

/// Records that no container of `pod` runs on an older configuration: its
/// start or restart succeeded after the deposit, or nothing runs at all (a
/// switched-off pod always starts from the deposited files).
pub fn mark_applied(reference_dir: &Path, pod: &ProjectPod) -> std::io::Result<()> {
    super::units::write_atomically(
        &applied_marker_path(reference_dir, &pod.slug),
        &pod_configuration(pod),
    )
}

/// Whether an applied marker exists for `slug`, whatever it records: an
/// enabled pod observed inactive WITHOUT one has no successful gesture on
/// record, its start failed at a switch or a launch, and the startup may
/// retry it, where a pod stopped by hand keeps its marker (review of
/// PR #63).
/// Whether a prior gesture verifiably recorded this pod as applied: the
/// marker must be READABLE, an unreadable one is indeterminate, and
/// classifying it as a prior success would skip the failed-start fallback
/// and overwrite it as current without ever starting the pod (review of
/// PR #63).
pub fn has_applied_marker(reference_dir: &Path, slug: &str) -> std::io::Result<bool> {
    match std::fs::read_to_string(applied_marker_path(reference_dir, slug)) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// Drops the applied marker of `slug`, so the next launch sees the pod as
/// pending reconciliation again: the invalidation a failed boot-time
/// gesture leaves behind, without it, a current marker would read as
/// applied while the enabled pod stays down for good (review of PR #63).
/// An absent marker is a no-op.
pub fn clear_applied_marker(reference_dir: &Path, slug: &str) -> std::io::Result<()> {
    match std::fs::remove_file(applied_marker_path(reference_dir, slug)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        // A marker that cannot be removed is OVERWRITTEN with a value no
        // rendering ever matches: a failed gesture returning with the
        // stale marker still current would exclude the pod from every
        // later launch's reconciliation for good, the in-memory error
        // dies with the process (review of PR #63).
        Err(remove_error) => {
            match std::fs::write(applied_marker_path(reference_dir, slug), "#stale") {
                Ok(()) => Ok(()),
                Err(_) => Err(remove_error),
            }
        }
    }
}

/// The previously deposited member Units the current resolution no longer
/// emits: for each pod, the catalog's stale complement filtered to the files
/// a past deposit actually wrote (the host reference copy is the record of
/// what was deposited, ADR 0017). The redeposit removes them so a service
/// dropped from the `.env`, or moved to another engine, cannot restart with
/// the pod.
pub fn stale_member_units(pods: &[ProjectPod], reference_dir: &Path) -> Vec<Unit> {
    pods.iter()
        .flat_map(|pod| catalog::project_stale_member_units(&pod.spec()))
        .filter(|unit| reference_dir.join(unit.file_name()).is_file())
        .collect()
}

/// Only a regular template inside the project may seed a new checkout.
fn compiled_template(root: &Path) -> Result<Option<String>> {
    let path = root.join(".env.example");
    match path.symlink_metadata() {
        Ok(meta) if meta.is_file() => Ok(Some(std::fs::read_to_string(path)?)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
        Ok(_) => Err(ServiceError::InvalidInput(
            ".env.example must be a regular file".into(),
        )),
    }
}

/// Only the explicit first start can seed the environment. Never replace
/// a developer's file, even one created while images were being pulled.
pub(super) fn seed_compiled_env(pod: &ProjectPod) -> Result<bool> {
    use crate::domain::projects::generation::env_editor::set_env_values;
    use base64::Engine;
    use std::io::Write;
    if pod.runtime.is_php() {
        return Ok(false);
    }
    let target = pod.path.join(".env");
    match target.symlink_metadata() {
        Ok(_) => return Ok(false),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    let Some(template) = compiled_template(&pod.path)? else {
        return Ok(false);
    };
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|e| ServiceError::InitFailed(e.to_string()))?;
    let key = format!(
        "base64:{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    );
    let url = format!("https://{}.dev.localhost", pod.slug);
    let contents = set_env_values(&template, &[("APP_KEY", &key), ("APP_URL", &url)]);
    let mut file = tempfile::NamedTempFile::new_in(&pod.path)?;
    file.write_all(contents.as_bytes())?;
    match file.persist_noclobber(target) {
        Ok(_) => Ok(true),
        Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => Ok(true),
        Err(e) => Err(e.error.into()),
    }
}

/// Reads the project's dotenv cascade and derives its stateful services
/// (issue #48). Symfony's `loadEnv` order: `.env`, `.env.local` (skipped
/// when `APP_ENV` is `test`), `.env.<env>`, `.env.<env>.local`, later files
/// overriding, which the last-wins parsing reproduces by concatenation,
/// `APP_ENV` re-read after `.env.local` exactly like `loadEnv`. A Laravel
/// project simply has none of the override files. A missing file
/// contributes nothing; any other read failure surfaces, a silently
/// dropped member would deposit a pod whose app has no database.
fn derive_services_from_env(project: &Project) -> Result<env_services::DerivedServices> {
    let path = Path::new(&project.path);
    let name = &project.name;
    let read_optional = |file_name: &str| -> Result<Option<String>> {
        let file = path.join(file_name);
        match std::fs::read_to_string(&file) {
            Ok(content) => Ok(Some(content)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(ServiceError::InitFailed(format!(
                "unreadable {file_name} of project {name} at {}: {e}",
                file.display()
            ))),
        }
    };
    let base = read_optional(".env")?;
    if !project.runtime.is_php() {
        let text = match base {
            Some(text) => text,
            None => compiled_template(path)?.unwrap_or_default(),
        };
        return Ok(env_services::derive_compiled_services(&text));
    }
    // The cascade is Symfony's loader semantics: Laravel loads .env alone,
    // and an .env.local left by another tool must not override it.
    if !is_symfony_project(path) {
        return Ok(env_services::derive_services(
            &base.unwrap_or_default(),
            env_services::Dialect::Laravel,
        ));
    }
    // loadEnv loads .env.dist as the base when .env does not exist.
    let mut text = match base {
        Some(text) => text,
        None => read_optional(".env.dist")?.unwrap_or_default(),
    };
    let app_env = |text: &str| {
        env_services::lookup(text, "APP_ENV", env_services::Dialect::Symfony)
            .unwrap_or_else(|| "dev".to_string())
    };
    if app_env(&text) != "test"
        && let Some(local) = read_optional(".env.local")?
    {
        text.push('\n');
        text.push_str(&local);
    }
    // Re-read after .env.local, exactly like loadEnv ($env is re-taken from
    // the populated environment there), and `local` names no suffix files.
    let env = app_env(&text);
    // The environment names a file: only a path-safe name may reach the
    // filesystem (APP_ENV is project data).
    if !env.is_empty()
        && env != "local"
        && env
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        for file_name in [format!(".env.{env}"), format!(".env.{env}.local")] {
            if let Some(extra) = read_optional(&file_name)? {
                text.push('\n');
                text.push_str(&extra);
            }
        }
    }
    Ok(env_services::derive_services(
        &text,
        env_services::Dialect::Symfony,
    ))
}

/// Whether the project is a Symfony application: its composer.json requires
/// symfony/framework-bundle or symfony/runtime. Best-effort, an unreadable
/// or unparsable composer.json reads as not Symfony.
fn is_symfony_project(path: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(path.join("composer.json")) else {
        return false;
    };
    let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) else {
        return false;
    };
    super::path_caches::declares_symfony(&json)
}

/// The ports of the shared native services, read once per resolution and
/// only when a project addresses one of them through the Proxy local: with
/// none, an unreadable service row cannot affect the resolution.
async fn shared_service_ports<'a>(
    pool: &SqlitePool,
    cached: &'a mut Option<ServicePorts>,
) -> &'a ServicePorts {
    if cached.is_none() {
        *cached = Some(core_ports::fetch_service_ports(pool).await);
    }
    cached.as_ref().expect("just read")
}

/// Which pods a move of this shared native service's port reaches, as a
/// predicate over the resolved pods, `None` when no pod can follow the
/// service at all, so the caller skips resolving them.
///
/// Only Reverb is followed: a project's `.env` addresses it through the
/// Proxy local, so the member's address is resolved from the installed
/// service, where Typesense and Garage keep the loopback port their own
/// `.env` carries. Only recreating a container propagates a pinned
/// variable, so this is what decides which pods a port change has to
/// redeposit (issue #138).
pub fn pods_following(service: ServiceId) -> Option<fn(&ProjectPod) -> bool> {
    match service {
        ServiceId::Reverb => Some(|pod| pod.reverb.is_some()),
        _ => None,
    }
}

/// The concrete PHP version of `project`: its own unless it carries the
/// `default` sentinel, exactly how the native Caddyfile resolves it. The
/// default is read once and cached in `default_php`, and only when a project
/// actually carries the sentinel: with none, an unset default cannot block
/// the switch.
async fn resolve_php_version(
    pool: &SqlitePool,
    project: &Project,
    default_php: &mut Option<String>,
) -> Result<String> {
    if project.php_version != VERSION_DEFAULT {
        return Ok(project.php_version.clone());
    }
    if let Some(cached) = default_php {
        return Ok(cached.clone());
    }
    let resolved = php_repo::get_default_php_version(pool).await?;
    *default_php = Some(resolved.clone());
    Ok(resolved)
}

/// The shell-safe slug of `project`, extracted from the hostname of its
/// local URL (the same hostname its Caddyfile serves). Database content is
/// data, never trusted: an unexpected shape surfaces as an error instead of
/// reaching the emitter's shell-safety assertion.
pub fn slug_from_local_url(project: &Project) -> Result<String> {
    let slug = project
        .local_url
        .strip_prefix("https://")
        .and_then(|rest| rest.split('/').next())
        .and_then(|host| host.strip_suffix(".dev.localhost"))
        .filter(|slug| {
            !slug.is_empty()
                && slug
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        })
        .ok_or_else(|| {
            ServiceError::InvalidInput(format!(
                "project {} has an unusable local URL: {}",
                project.name, project.local_url
            ))
        })?;
    Ok(slug.to_string())
}

/// The state the reference copy records for `project_id`, arbitrated by
/// its identity: `None` when never deposited (or held by a ghost). The
/// reconciliation gestures that follow the RECORDED state, a PHP update,
/// read it here, under the caller's lock (review of PR #63).
pub async fn recorded_state(
    pool: &SqlitePool,
    project_id: &str,
    reference_dir: &Path,
) -> Result<Option<bool>> {
    Ok(recorded_pod_state(pool, project_id, reference_dir)
        .await?
        .map(|recorded| recorded.switched_on))
}

/// Probe inside the web member. A forwarded port can accept connections
/// while the compiler is still running. Poll outside the mode lock so that
/// a cold build never prevents stopping this pod or starting another one.
pub async fn compiled_server_ready(
    podman: &impl crate::infra::podman::PodmanPort,
    project: &Project,
) -> Result<Option<bool>> {
    use crate::shared::shell::shell_quote;
    let slug = slug_from_local_url(project)?;
    let Some(container) = catalog::compiled_container_name(&slug, project.runtime) else {
        return Ok(None);
    };
    let name = shell_quote(&container);
    let probe = shell_quote(&format!(
        ": >/dev/tcp/127.0.0.1/{}",
        catalog::APPLICATION_HTTP_PORT
    ));
    let args = ["bash", "-c", &probe];
    let check = podman.exec(&name, &args);
    let result = tokio::time::timeout(std::time::Duration::from_secs(3), check).await;
    Ok(Some(matches!(result, Ok(Ok(output)) if output.success())))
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
    /// The compiler can be active for minutes before the server listens.
    pub application_ready: Option<bool>,
}

/// What a project's page reads of its own deposit: whether its pod is
/// switched on, and the identity its Units carry in the global observation.
/// The page picks them out of that one list by this very value, so the
/// arbitration of a reused slug stays where the copy is read (ADR 0017).
/// `None` means THIS project never deposited: no copy, or one pinned to
/// another identity.
pub async fn recorded_pod_state(
    pool: &SqlitePool,
    project_id: &str,
    reference_dir: &Path,
) -> Result<Option<ProjectPodState>> {
    let project = SqliteProjectRepository::new(pool.clone())
        .get_by_id(project_id)
        .await
        .map_err(|e| ServiceError::InvalidInput(e.to_string()))?;
    let slug = slug_from_local_url(&project)?;
    let identity = volume_key(&project.id).ok_or_else(|| {
        ServiceError::InvalidInput(format!(
            "project {} has an unusable id: {}",
            project.name, project.id
        ))
    })?;
    let copy_due = if project.runtime.is_php() {
        super::copy_due::of_project(reference_dir, &slug, &identity)?
    } else {
        Default::default()
    };
    let Some(switched_on) = desired_state(reference_dir, &slug, &identity)? else {
        return Ok(None);
    };
    Ok(Some(ProjectPodState {
        switched_on,
        identity,
        copy_due,
        application_ready: None,
        carries_schema_dump: project.runtime.is_php() && carries_schema_dump(&project),
    }))
}

/// Whether the project's `.env` names a Laravel connection whose SQL dump
/// its tree carries, which the load reads the same way. An unreadable
/// `.env` only costs the page its note.
fn carries_schema_dump(project: &Project) -> bool {
    let path = Path::new(&project.path);
    match derive_services_from_env(project) {
        Ok(derived) => derived
            .database
            .and_then(|database| database.schema_connection)
            .is_some_and(|connection| {
                matches!(
                    super::schema_dump::choose(path, &connection),
                    super::schema_dump::SchemaDump::Sql(_)
                )
            }),
        Err(e) => {
            log::warn!("[Mode] Schema dump of {} not read: {e}", project.name);
            false
        }
    }
}

/// The current birth flag and its revision. The revision doubles as the
/// gesture revision: a value differing from a gesture's own write proves a
/// NEWER explicit gesture completed while the lock was released, even one
/// writing the same boolean (review of PR #63).
pub async fn birth_state(pool: &SqlitePool, project_id: &str) -> Result<(bool, i64)> {
    SqliteProjectRepository::new(pool.clone())
        .birth_state(project_id)
        .await
        .map_err(|e| ServiceError::InvalidInput(e.to_string()))
}

/// Arbitrates a recorded copy state against the durable birth flag: the
/// flag is written FIRST by every explicit gesture and the copy only
/// advances on success, so a divergence after at least one gesture means
/// the latest gesture failed past its durable intent, honored over the
/// surviving opposite-valued copy. At revision zero the copy stays
/// authoritative: a bulk birth writes copies without touching the flag
/// (review of PR #63).
pub fn arbitrate_desired(recorded: bool, flag: bool, revision: i64) -> bool {
    if recorded != flag && revision > 0 {
        flag
    } else {
        recorded
    }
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

pub async fn record_birth_state(
    pool: &SqlitePool,
    project_id: &str,
    enabled: bool,
) -> Result<BirthWrite> {
    let revision = SqliteProjectRepository::new(pool.clone())
        .set_container_born_on(project_id, enabled)
        .await
        .map_err(|e| ServiceError::InvalidInput(e.to_string()))?;
    Ok(BirthWrite { revision })
}

/// The project's slug alone, for the gestures that must act even when its
/// spec cannot resolve: switching a project off operates from the deposited
/// identity (review of PR #63).
pub async fn project_slug(pool: &SqlitePool, project_id: &str) -> Result<String> {
    let project = SqliteProjectRepository::new(pool.clone())
        .get_by_id(project_id)
        .await
        .map_err(|e| ServiceError::InvalidInput(e.to_string()))?;
    slug_from_local_url(&project)
}

/// The deposited pod rendering without its `[Install]` section: the
/// switch-off of a project whose tree is gone cannot re-render the spec, so
/// the deposited identity itself is stripped (ADR 0017, the section's
/// absence IS the off state). The blank line separating the section is
/// dropped with it.
pub fn strip_install_section(content: &str) -> String {
    let mut kept: Vec<&str> = Vec::new();
    let mut in_install = false;
    for line in content.lines() {
        if line.trim() == "[Install]" {
            in_install = true;
            if kept.last().is_some_and(|last| last.trim().is_empty()) {
                kept.pop();
            }
            continue;
        }
        if in_install {
            if line.trim_start().starts_with('[') {
                in_install = false;
                kept.push(line);
            }
            continue;
        }
        kept.push(line);
    }
    let mut stripped = kept.join("\n");
    if !stripped.is_empty() {
        stripped.push('\n');
    }
    stripped
}

/// Whether a project's pod is switched on: its deposited reference copy
/// exists, records this very project's identity, and carries the
/// `[Install]` section (ADR 0017). A project never deposited, or a ghost
/// copy left by a deleted project whose slug this one reuses, reads as
/// off: nothing runs for THIS project.
pub fn project_is_switched_on(reference_dir: &Path, slug: &str, volume_key: &str) -> Result<bool> {
    Ok(desired_state(reference_dir, slug, volume_key)?.unwrap_or(false))
}

/// The identity a deposited pod rendering records, from its leading
/// `# FadogenProject=` line (emitted by the pod renderer).
fn recorded_identity(content: &str) -> Option<&str> {
    content
        .lines()
        .find_map(|line| line.strip_prefix("# FadogenProject="))
}

/// Host-side token recording that a launch could not read the pre-deposit
/// Quadlet inventory. The boot-participation information for that launch is
/// lost for good, the next launch reads a complete, post-deposit inventory
///, so the pending reconciliation error is re-persisted at every later
/// launch until a full Container switch clears the token: its explicit
/// start gestures repair any pod the lost boot left down, without the app
/// ever restarting a manually stopped pod on its own (ADR 0017, review of
/// PR #63). The `.marker` extension keeps it out of every Unit-file scan.
const INVENTORY_UNREAD_MARKER: &str = "inventory-unread.marker";

/// Records that this launch could not read the pre-deposit inventory.
pub fn mark_inventory_unread(reference_dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(reference_dir)?;
    std::fs::write(reference_dir.join(INVENTORY_UNREAD_MARKER), "#")
}

/// Whether a previous launch left the inventory-unread token behind. An
/// indeterminate read is an error, never "absent": collapsing it would let
/// the launch report clean while a pod that missed its boot stays down for
/// good (review of PR #63).
pub fn inventory_unread(reference_dir: &Path) -> std::io::Result<bool> {
    match std::fs::metadata(reference_dir.join(INVENTORY_UNREAD_MARKER)) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// Clears the token: a full Container switch ran its start gestures.
pub fn clear_inventory_unread(reference_dir: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(reference_dir.join(INVENTORY_UNREAD_MARKER)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        // Surfaced: with the token surviving, every later launch would
        // re-publish the inventory-unread error and the advertised retry
        // could never clear the banner (review of PR #63).
        Err(e) => Err(e),
    }
}

/// Whether catalog-shaped files of `slug`'s family exist in the reference
/// dir with NO identity-bearing `.pod` copy beside them: member or volume
/// copies left by a failed partial deposit cannot prove their owner, a
/// deleted project's residue under a reused hostname would otherwise be
/// preserved by the sweep and adopted by the next deposit (review of
/// PR #63). Reclaimed conservatively: a living project's own partial
/// residue is redeposited whole by its next rollout anyway.
fn identityless_family(reference_dir: &Path, slug: &str) -> Result<bool> {
    let pod_file = catalog::project_pod_file_name(slug);
    let entries = match std::fs::read_dir(reference_dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => {
            return Err(ServiceError::InitFailed(format!(
                "unreadable reference dir {}: {e}",
                reference_dir.display()
            )));
        }
    };
    for entry in entries {
        let entry = entry.map_err(|e| {
            ServiceError::InitFailed(format!(
                "unreadable reference dir {}: {e}",
                reference_dir.display()
            ))
        })?;
        if let Some(name) = entry.file_name().to_str()
            && name != pod_file
            && catalog::file_belongs_to_project(slug, name)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Host-side token recording that an explicit OFF gesture deposited OFF
/// but could not stop the pod, and BOTH ON reversions failed too: the copy
/// and the flag then agree on OFF, so nothing else remembers the missing
/// stop, the next bulk reconciliation would try-restart the running pod
/// and mark it applied. The token routes it through the replayed-OFF stop
/// instead, and is consumed by that successful stop (review of PR #63).
fn stop_pending_file_name(slug: &str) -> String {
    format!("fadogen-{slug}.stop-pending")
}

pub fn mark_stop_pending(reference_dir: &Path, slug: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(reference_dir)?;
    std::fs::write(reference_dir.join(stop_pending_file_name(slug)), "#")
}

/// An indeterminate read is an error, never "absent": collapsing it would
/// demote a required OFF stop back to try-restart (review of PR #63).
pub fn stop_pending(reference_dir: &Path, slug: &str) -> std::io::Result<bool> {
    match std::fs::metadata(reference_dir.join(stop_pending_file_name(slug))) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

pub fn clear_stop_pending(reference_dir: &Path, slug: &str) -> std::io::Result<()> {
    match std::fs::remove_file(reference_dir.join(stop_pending_file_name(slug))) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Settles the durable Machine tokens after a container reconciliation
/// pass (ADR 0025).
///
/// A pass that ended with a failure keeps BOTH: a stale token only
/// re-schedules idempotent gestures at the next launch, where a consumed
/// one would strand a pod the failure left down (issue #67). A pass that
/// settled cleanly consumes the machine-boot token, every owed boot
/// gesture ran, was legitimately skipped or left its pod visibly pending,
/// and, when it was the user's own "Reconcile the containers" gesture, the
/// inventory-unread token too: that gesture is exactly what the token asks
/// for, where a launch can only publish it.
///
/// A machine-boot token that cannot be removed is benign and only logged: a
/// survivor re-schedules idempotent gestures and publishes no error. A
/// surviving inventory-unread token is not, and surfaces: left standing, it
/// would make every later launch publish an error the advertised retry can
/// never clear (review of PR #63).
pub fn settle_machine_tokens(
    reference_dir: &Path,
    settled: bool,
    gesture: bool,
) -> std::io::Result<()> {
    if !settled {
        return Ok(());
    }
    if let Err(e) = clear_machine_boot_pending(reference_dir) {
        log::warn!("[Mode] Machine-boot token not cleared: {e}");
    }
    if gesture {
        clear_inventory_unread(reference_dir)?;
    }
    Ok(())
}

/// Host-side token recording that the app booted the Machine (or waited on
/// a boot in flight) and the boot gestures owed to that boot may not have
/// run yet: it is written BEFORE the Machine is driven and consumed only
/// after the startup rollout drove every owed gesture, or by a full
/// Container switch whose explicit start gestures repair everything. A kill
/// between the boot and the gestures, a window spanning the whole image
/// pre-pull, would otherwise leave the next launch a running Machine
/// (machine_booted false), a complete Quadlet listing and current applied
/// markers: no gesture is replanned and an enabled pod that missed its boot
/// stays down for good (issue #67). A launch finding the token treats the
/// Machine as app-booted; a stale token is benign, `start` is a no-op on a
/// running pod and the InvocationID arbitration preserves manual stops.
const MACHINE_BOOT_PENDING: &str = "machine-boot.pending";

pub fn mark_machine_boot_pending(reference_dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(reference_dir)?;
    std::fs::write(reference_dir.join(MACHINE_BOOT_PENDING), "#")
}

/// An indeterminate read is reported as such: the caller treats it as a
/// present token, over-scheduling the benign boot gestures rather than
/// stranding a pod that missed its boot.
pub fn machine_boot_pending(reference_dir: &Path) -> std::io::Result<bool> {
    match std::fs::metadata(reference_dir.join(MACHINE_BOOT_PENDING)) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

pub fn clear_machine_boot_pending(reference_dir: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(reference_dir.join(MACHINE_BOOT_PENDING)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Whether the reference copy under this slug is pinned to ANOTHER
/// project's identity, the ghost a failed orphan cleanup left behind,
/// whose freed hostname a new project reuses. A per-project gesture must
/// not deposit over it: overwriting the copy would adopt the ghost's
/// still-running workload as this project's (review of PR #63). No copy at
/// all, or one carrying this identity, is not foreign.
pub fn foreign_identity_copy(reference_dir: &Path, slug: &str, volume_key: &str) -> Result<bool> {
    let file = reference_dir.join(catalog::project_pod_file_name(slug));
    match std::fs::read_to_string(&file) {
        Ok(content) => Ok(recorded_identity(&content) != Some(volume_key)),
        // No pod copy: family files without their identity bearer are a
        // partial-deposit residue that cannot prove its owner, treated as
        // foreign so the sweep reclaims it before any deposit (review of
        // PR #63).
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            identityless_family(reference_dir, slug)
        }
        Err(e) => Err(ServiceError::InitFailed(format!(
            "unreadable pod reference copy {}: {e}",
            file.display()
        ))),
    }
}

/// Reads the desired state from the host reference copy of the pod file:
/// the presence of its `[Install]` section (ADR 0017). `None` when no
/// reference copy exists, the project was never deposited, or when the
/// copy records another identity: a deleted project's ghost copy must not
/// hand its desired state to a project reusing the freed slug (review of
/// PR #63). Any other read failure propagates: the copy is the source of
/// truth, and treating an unreadable one as never-deposited would silently
/// rewrite it.
fn desired_state(reference_dir: &Path, slug: &str, volume_key: &str) -> Result<Option<bool>> {
    let file = reference_dir.join(catalog::project_pod_file_name(slug));
    match std::fs::read_to_string(&file) {
        Ok(content) => {
            if recorded_identity(&content) != Some(volume_key) {
                return Ok(None);
            }
            Ok(Some(content.lines().any(|line| line.trim() == "[Install]")))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(ServiceError::InitFailed(format!(
            "unreadable pod reference copy {}: {e}",
            file.display()
        ))),
    }
}

/// Whether a Unit file stem read from the reference dir may travel to the
/// remote shell: Fadogen only ever writes lowercase alphanumeric plus hyphens,
/// and service names derived from a stem end up unquoted on `systemctl`
/// command lines, a foreign file must be ignored, never forwarded.
fn is_shell_safe_stem(stem: &str) -> bool {
    !stem.is_empty()
        && stem
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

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

/// The deposited files of projects that no longer exist: a deleted project
/// keeps its pod running, holding its published port and coming back at
/// every Machine boot, and its ghost reference copy would hand its desired
/// state to a future project reusing the slug (ADR 0017). The orphan slugs
/// derive from the reference `.pod` stems, a deleted project's volume_key
/// is no longer in the database, and every file is attributed by the
/// shapes the catalog emits ([`catalog::file_belongs_to_project`]): a plain
/// prefix match would swallow the files of a living `app-db` under a
/// deleted `app` (review of PR #59), and a longest-slug rule would swallow
/// the living `app` project's `fadogen-app-php.container` under a deleted
/// `app-php` (review of PR #63).
///
/// `living` maps each living slug to its volume key, and the deposited
/// `.pod`'s `# FadogenProject=` line arbitrates a reused slug: a living slug
/// whose deposited pod records ANOTHER identity holds a deleted project's
/// ghost family, pod, containers, marker, and the volumes whose file name
/// carries a foreign key, which is removed so the living project can
/// deposit its own files (review of PR #63). A file the living identity
/// actually owns is never removed. Only Unit files and markers are listed:
/// the named volumes in the Machine survive their project, the purge stays
/// an explicit gesture.
pub fn orphan_project_units(
    reference_dir: &Path,
    living: &std::collections::HashMap<String, String>,
) -> Result<OrphanUnits> {
    let mut files: Vec<String> = Vec::new();
    match std::fs::read_dir(reference_dir) {
        Ok(entries) => {
            for entry in entries {
                let entry = entry.map_err(|e| {
                    ServiceError::InitFailed(format!(
                        "unreadable reference dir {}: {e}",
                        reference_dir.display()
                    ))
                })?;
                // A reference copy is a file: the directories beside them,
                // the copy-due tokens and the database receipts, hold
                // nothing this scan classifies.
                if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    continue;
                }
                if let Some(name) = entry.file_name().to_str() {
                    files.push(name.to_string());
                }
            }
        }
        // No reference dir: nothing was ever deposited.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(OrphanUnits {
                units: Vec::new(),
                markers: Vec::new(),
            });
        }
        Err(e) => {
            return Err(ServiceError::InitFailed(format!(
                "unreadable reference dir {}: {e}",
                reference_dir.display()
            )));
        }
    }

    // Every catalog-shaped file names a slug, not only the `.pod` copies:
    // a partial deposit can leave member copies behind with no pod file at
    // all, and a scan keyed on pods alone would report a clean sweep while
    // those members survive in the Machine and the reference dir for good
    // (review of PR #63). The orphans are the slugs no living project
    // claims, sorted for a deterministic attribution.
    let mut orphan_slugs: Vec<String> = files
        .iter()
        .filter_map(|name| catalog::project_slug_of_file(name))
        .filter(|slug| is_shell_safe_stem(slug) && !living.contains_key(*slug))
        .map(str::to_string)
        .collect();
    orphan_slugs.sort();
    orphan_slugs.dedup();

    // The living slugs whose deposited `.pod` records another identity: a
    // deleted project's ghost still holding a reused slug. Its whole file
    // family is reclaimed below. An unreadable copy aborts the sweep
    // instead, classifying it either way guesses: non-ghost would let the
    // sweep report success and a switch then adopt an unremoved ghost
    // under the living identity, ghost would tear down what may be the
    // living project's own pod (review of PR #63).
    let mut ghost_living: std::collections::HashSet<&str> = std::collections::HashSet::new();
    for (slug, key) in living {
        let path = reference_dir.join(catalog::project_pod_file_name(slug));
        let pod_file = catalog::project_pod_file_name(slug);
        match std::fs::read_to_string(&path) {
            Ok(content) => {
                if recorded_identity(&content) != Some(key.as_str()) {
                    ghost_living.insert(slug.as_str());
                }
            }
            // No pod copy: a family without its identity bearer cannot
            // prove its owner, reclaimed conservatively, a living
            // project's own partial residue is redeposited whole by its
            // next rollout anyway (review of PR #63).
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if files
                    .iter()
                    .any(|f| f != &pod_file && catalog::file_belongs_to_project(slug, f))
                {
                    ghost_living.insert(slug.as_str());
                }
            }
            Err(e) => {
                return Err(ServiceError::InitFailed(format!(
                    "unreadable pod reference copy {}: {e}",
                    path.display()
                )));
            }
        }
    }

    // The volume key a member volume file name carries for `slug`
    // (`fadogen-<slug>-<key>-<engine>-data.volume`).
    let volume_file_key = |slug: &str, file_name: &str| -> Option<String> {
        file_name
            .strip_prefix("fadogen-")?
            .strip_prefix(slug)?
            .strip_prefix('-')?
            .strip_suffix("-data.volume")?
            .split_once('-')
            .map(|(key, _)| key.to_string())
    };

    // Grouped per orphan slug, slugs sorted for a deterministic sequence.
    #[derive(Default)]
    struct SlugFiles {
        pods: Vec<String>,
        volumes: Vec<String>,
        containers: Vec<String>,
    }
    let mut per_slug: std::collections::BTreeMap<String, SlugFiles> =
        std::collections::BTreeMap::new();
    let mut markers = Vec::new();
    for name in &files {
        // A foreign file's name must never reach a remote command line.
        let stem = name
            .rsplit_once('.')
            .map_or(name.as_str(), |(stem, _)| stem);
        if !is_shell_safe_stem(stem) {
            log::warn!("[Mode] Ignoring reference file with an unsafe name: {name}");
            continue;
        }
        // A file the living identity actually owns is never removed; a
        // living slug's ghost family (another identity in the deposited
        // pod, a foreign key in a volume name) is reclaimed.
        let living_owner = living
            .iter()
            .find(|(slug, _)| catalog::file_belongs_to_project(slug, name));
        let owner = match living_owner {
            Some((slug, key)) => {
                let ghost = if name.ends_with(".volume") {
                    volume_file_key(slug, name).as_deref() != Some(key.as_str())
                } else {
                    ghost_living.contains(slug.as_str())
                };
                if !ghost {
                    continue;
                }
                slug
            }
            None => {
                let Some(owner) = orphan_slugs
                    .iter()
                    .find(|slug| catalog::file_belongs_to_project(slug, name))
                else {
                    continue;
                };
                owner
            }
        };
        let slug_files = per_slug.entry(owner.clone()).or_default();
        if let Some(stem) = name.strip_suffix(".pod") {
            slug_files.pods.push(stem.to_string());
        } else if let Some(stem) = name.strip_suffix(".volume") {
            slug_files.volumes.push(stem.to_string());
        } else if let Some(stem) = name.strip_suffix(".container") {
            slug_files.containers.push(stem.to_string());
        } else if name.strip_suffix(".applied").is_some()
            || name.strip_suffix(".stop-pending").is_some()
        {
            // Host-only bookkeeping files go with their family: a
            // stop-pending token surviving its deleted project would later
            // classify a reused hostname's manually started pod as a
            // replayed failed OFF and stop it (review of PR #63).
            markers.push(reference_dir.join(name));
        }
    }

    let mut units: Vec<Unit> = Vec::new();
    for mut slug_files in per_slug.into_values() {
        slug_files.volumes.sort();
        slug_files.containers.sort();
        units.extend(
            slug_files
                .pods
                .into_iter()
                .map(|stem| crate::domain::units::model::PodUnit::new(stem).into()),
        );
        units.extend(
            slug_files
                .volumes
                .into_iter()
                .map(|stem| crate::domain::units::model::VolumeUnit::new(stem).into()),
        );
        // Removal only reads names; the image is the constructor's toll.
        units.extend(slug_files.containers.into_iter().map(|stem| {
            crate::domain::units::model::ContainerUnit::new(
                stem,
                catalog::removal_placeholder_image(),
            )
            .into()
        }));
    }
    markers.sort();
    Ok(OrphanUnits { units, markers })
}

/// The living slugs whose deposited `.pod` still records ANOTHER identity:
/// a deleted project's ghost holding a reused slug. After a FAILED orphan
/// removal, the switch must neither redeposit nor drive these slugs, the
/// new rendering would take over the ghost's identity file while the ghost
/// pod may still run, and later sweeps could then never stop it (review of
/// PR #63). An unreadable copy reads as not ghost-held, like the sweep's
/// own arbitration.
pub async fn ghost_held_living_slugs(
    pool: &SqlitePool,
    reference_dir: &Path,
) -> Result<std::collections::HashSet<String>> {
    let repo = SqliteProjectRepository::new(pool.clone());
    let projects = repo
        .get_all()
        .await
        .map_err(|e| ServiceError::InvalidInput(e.to_string()))?;
    let mut ghost_held = std::collections::HashSet::new();
    for project in &projects {
        let slug = slug_from_local_url(project)?;
        let key = volume_key(&project.id).ok_or_else(|| {
            ServiceError::InvalidInput(format!(
                "project {} has an unusable id: {}",
                project.name, project.id
            ))
        })?;
        let path = reference_dir.join(catalog::project_pod_file_name(&slug));
        match std::fs::read_to_string(&path) {
            Ok(content) => {
                if recorded_identity(&content) != Some(key.as_str()) {
                    ghost_held.insert(slug);
                }
            }
            // No pod copy: an identity-less family is held conservatively,
            // exactly like the sweep classifies it, and so is a slug
            // whose deletion tombstone names ANOTHER identity: the old
            // project's residue may exist only remotely, invisible to
            // every host-file check, and depositing over it before the
            // sweep consumed the tombstone would adopt it (review of
            // PR #63).
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if identityless_family(reference_dir, &slug)?
                    || has_differing_tombstone(reference_dir, &slug, &key)
                {
                    ghost_held.insert(slug);
                }
            }
            // Unreadable: held conservatively, a gesture must not deposit
            // over a copy whose identity cannot be established (review of
            // PR #63).
            Err(_) => {
                ghost_held.insert(slug);
            }
        }
    }
    Ok(ghost_held)
}

/// Removes the deposited Units of every project no longer in the database:
/// stop, rm, daemon-reload through [`super::units::remove_units`] (reference
/// copies included), then the host-side applied markers. Living slugs come
/// from the whole database, a project whose tree is missing is skipped by
/// the resolution but NOT deleted, and its Units must survive. A project
/// row whose local URL is unusable aborts the removal instead: guessing its
/// slug wrong could tear down a living project's pod.
///
/// Returns whether anything was removed: the caller must then supersede any
/// in-flight startup snapshot, which may still hold the deleted project
/// resolved and would redeposit it (review of PR #63).
/// The deletion tombstone of `slug`: written at every project deletion,
/// whatever the active mode, and consumed by the next Container sweep. A
/// first deposit can land remote Quadlets and lose the Machine before ANY
/// host reference copy is written; once the row is gone, possibly while
/// Native mode was active, only this durable identity can make that
/// residue discoverable (review of PR #63). The `.tombstone` extension
/// keeps it out of every Unit-file scan.
fn tombstone_file_name(slug: &str) -> String {
    format!("fadogen-{slug}.tombstone")
}

/// Serializes every tombstone read-modify-write: a deletion appending a
/// reused slug's new identity can otherwise interleave with the sweep's
/// consumption, whose stale snapshot would then overwrite, and lose, the
/// freshly appended key, the residue's only durable identity (review of
/// PR #63). Both critical sections are fully synchronous, so a plain mutex
/// is never held across an await.
static TOMBSTONE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Records a deleted project's identity for the next Container sweep. A
/// tombstone already standing for the slug is MERGED, never overwritten: a
/// reused hostname deleted again must not erase the first deletion's
/// identity, whose keyed volume Quadlets would then stay undiscoverable
/// forever, one identity per line (review of PR #63).
pub fn write_deletion_tombstone(
    reference_dir: &Path,
    slug: &str,
    volume_key: &str,
) -> std::io::Result<()> {
    let _guard = TOMBSTONE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    std::fs::create_dir_all(reference_dir)?;
    let path = reference_dir.join(tombstone_file_name(slug));
    let mut keys: Vec<String> = match std::fs::read_to_string(&path) {
        Ok(existing) => existing
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_string)
            .collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(e),
    };
    if !keys.iter().any(|key| key == volume_key) {
        keys.push(volume_key.to_string());
    }
    // Atomic: a truncate-then-write could lose every pending identity if
    // the process dies in between, the token is those identities' only
    // durable trace (review of PR #63).
    super::units::write_atomically(&path, &keys.join("\n"))
}

/// The pending deletion tombstones: (slug, volume key), shell-safe only.
fn deletion_tombstones(reference_dir: &Path) -> Result<Vec<(String, String)>> {
    let entries = match std::fs::read_dir(reference_dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => {
            return Err(ServiceError::InitFailed(format!(
                "unreadable reference dir {}: {e}",
                reference_dir.display()
            )));
        }
    };
    let mut tombstones = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| {
            ServiceError::InitFailed(format!(
                "unreadable reference dir {}: {e}",
                reference_dir.display()
            ))
        })?;
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        let Some(slug) = name
            .strip_prefix("fadogen-")
            .and_then(|rest| rest.strip_suffix(".tombstone"))
        else {
            continue;
        };
        // A tombstone that cannot be read, or whose identity is malformed
        //, may be the only evidence of another identity's remote residue:
        // the sweep fails closed instead of silently reporting a clean run
        // the per-project guard would then trust (review of PR #63).
        let content = std::fs::read_to_string(entry.path())
            .map_err(|e| ServiceError::InitFailed(format!("unreadable tombstone {name}: {e}")))?;
        let keys: Vec<&str> = content
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect();
        if !is_shell_safe_stem(slug)
            || keys.is_empty()
            || keys
                .iter()
                .any(|key| !key.chars().all(|c| c.is_ascii_alphanumeric()))
        {
            return Err(ServiceError::InitFailed(format!(
                "malformed tombstone {name}"
            )));
        }
        for key in keys {
            tombstones.push((slug.to_string(), key.to_string()));
        }
    }
    tombstones.sort();
    Ok(tombstones)
}

/// Whether a deletion tombstone stands under `slug` with ANOTHER identity:
/// a deleted project's residue may exist only remotely, no host reference
/// family for [`foreign_identity_copy`] to see, and a per-project deposit
/// over that slug must run the sweep first, so the tombstone pass reclaims
/// the old family before the new one lands (review of PR #63).
pub fn has_differing_tombstone(reference_dir: &Path, slug: &str, volume_key: &str) -> bool {
    match std::fs::read_to_string(reference_dir.join(tombstone_file_name(slug))) {
        Ok(key) => key.trim() != volume_key,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        // An unreadable tombstone may be the ONLY remaining evidence that
        // the remote workload belongs to another identity: failing open
        // would deposit over the possibly running ghost. Conservatively
        // differing, the guard then runs the sweep, whose own reads
        // surface the real story (review of PR #63).
        Err(_) => true,
    }
}

/// Consumes ONE identity from a slug's tombstone, removing the file once
/// no identity remains. Fallible: a token that cannot be consumed would
/// repeat the blind removal at every later sweep and recreate the banner
/// whenever the Machine is unavailable, the sweep must not report a
/// completed run over it (review of PR #63).
fn clear_deletion_tombstone_key(reference_dir: &Path, slug: &str, volume_key: &str) -> Result<()> {
    let _guard = TOMBSTONE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let path = reference_dir.join(tombstone_file_name(slug));
    let io_err = |e: std::io::Error| {
        ServiceError::InitFailed(format!(
            "the tombstone of {slug} could not be consumed: {e}"
        ))
    };
    let content = match std::fs::read_to_string(&path) {
        Ok(content) => content,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(io_err(e)),
    };
    let remaining: Vec<&str> = content
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && *line != volume_key)
        .collect();
    if remaining.is_empty() {
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(io_err(e)),
        }
    } else {
        // Atomic for the same reason as the merging write: the remaining
        // identities must never be lost to a truncated rewrite (review of
        // PR #63).
        super::units::write_atomically(&path, &remaining.join("\n")).map_err(io_err)
    }
}

/// The blind, identity-driven half of the orphan sweep: every pending
/// deletion tombstone whose slug no living project claims has every file
/// name the catalog can have emitted for its identity stopped and removed
/// remotely, host homonyms and marker included, then the tombstone is
/// consumed. A living slug's tombstone is dropped: the reused hostname is
/// governed by the identity checks instead (review of PR #63).
async fn remove_tombstoned_residue(
    podman: &impl crate::infra::podman::PodmanPort,
    pool: &SqlitePool,
    reference_dir: &Path,
) -> Result<bool> {
    let tombstones = deletion_tombstones(reference_dir)?;
    if tombstones.is_empty() {
        return Ok(false);
    }
    let repo = SqliteProjectRepository::new(pool.clone());
    let projects = repo
        .get_all()
        .await
        .map_err(|e| ServiceError::InvalidInput(e.to_string()))?;
    let mut living: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    for project in &projects {
        let slug = slug_from_local_url(project)?;
        let key = volume_key(&project.id).ok_or_else(|| {
            ServiceError::InvalidInput(format!(
                "project {} has an unusable id: {}",
                project.name, project.id
            ))
        })?;
        living.insert(slug, key);
    }
    let mut removed = false;
    for (slug, tombstone_key) in &tombstones {
        // A reused hostname: the tombstone still names the OLD identity's
        // residue. With the living project's own pod copy deposited, the
        // homonymous remote files are the living project's, only the old
        // identity's volumes remain removable by name; with no such copy,
        // any homonymous remote residue is the old project's, removed
        // whole (review of PR #63). A tombstone matching the living
        // identity names nothing foreign and is simply dropped.
        let names = match living.get(slug) {
            Some(living_key) if living_key == tombstone_key => {
                // The identity still lives: this tombstone was written by
                // a deletion that has not committed yet, the write
                // precedes the row removal, and deletions do not hold the
                // mode switch lock, or by one that failed right after.
                // Erased here, a rollout resolved before the row vanished
                // could still deposit the project, fail past its remote
                // writes, and leave residue with no row, copy or tombstone
                // to discover it. Left in place: it names nothing foreign
                // and triggers nothing while the identity lives, and the
                // committed deletion's own sweep consumes it (review of
                // PR #63).
                continue;
            }
            Some(living_key) => {
                if desired_state(reference_dir, slug, living_key)?.is_some() {
                    catalog::project_unit_file_names(slug, tombstone_key)
                        .into_iter()
                        .filter(|name| name.ends_with(".volume"))
                        .collect::<Vec<_>>()
                } else {
                    catalog::project_unit_file_names(slug, tombstone_key)
                }
            }
            None => catalog::project_unit_file_names(slug, tombstone_key),
        };
        blind_remove_identity(podman, reference_dir, slug, &names).await?;
        clear_deletion_tombstone_key(reference_dir, slug, tombstone_key)?;
        removed = true;
    }
    Ok(removed)
}

/// Blindly stops and removes the given catalog-shaped file `names` of
/// `slug`, remotely and in the host reference dir: the identity-derived
/// removal for residue no host file can name, a deleted project's
/// tombstone, or a degraded switch-off whose reference copy never landed
/// (review of PR #63). The pod service is stopped only when the whole
/// family goes (the `.pod` name is present): a volumes-only pass must not
/// stop, nor unmark, a living project's homonymous pod.
pub(crate) async fn blind_remove_identity(
    podman: &impl crate::infra::podman::PodmanPort,
    reference_dir: &Path,
    slug: &str,
    names: &[String],
) -> Result<()> {
    let stop_pod = names.iter().any(|name| name.ends_with(".pod"));
    if stop_pod {
        let pod_service = format!("fadogen-{slug}-pod.service");
        match podman.systemctl_user(&["stop", &pod_service]).await {
            Ok(output) if output.success() || output.code == Some(5) => {}
            Ok(output) => {
                return Err(ServiceError::MachineUnavailable(format!(
                    "`systemctl --user stop` failed: {}",
                    output.stderr.trim()
                )));
            }
            Err(e) => return Err(super::machine::unavailable(e)),
        }
    }
    let targets: Vec<String> = names
        .iter()
        .map(|name| super::units::quadlet_target(podman.channel(), name))
        .collect();
    let mut command = vec!["rm", "-f"];
    command.extend(targets.iter().map(String::as_str));
    match podman.ssh(&command, None).await {
        Ok(output) if output.success() => {}
        Ok(output) => {
            return Err(ServiceError::MachineUnavailable(format!(
                "`rm` failed: {}",
                output.stderr.trim()
            )));
        }
        Err(e) => return Err(super::machine::unavailable(e)),
    }
    super::units::daemon_reload(podman).await?;
    for name in names {
        match std::fs::remove_file(reference_dir.join(name)) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    if stop_pod {
        clear_applied_marker(reference_dir, slug)?;
        clear_stop_pending(reference_dir, slug).map_err(|e| {
            ServiceError::InitFailed(format!(
                "the stop-pending token of {slug} could not be removed: {e}"
            ))
        })?;
    }
    Ok(())
}

pub async fn remove_orphan_project_units(
    podman: &impl crate::infra::podman::PodmanPort,
    pool: &SqlitePool,
    reference_dir: &Path,
) -> Result<bool> {
    let repo = SqliteProjectRepository::new(pool.clone());
    let projects = repo
        .get_all()
        .await
        .map_err(|e| ServiceError::InvalidInput(e.to_string()))?;
    let mut living = std::collections::HashMap::new();
    for project in &projects {
        let key = volume_key(&project.id).ok_or_else(|| {
            ServiceError::InvalidInput(format!(
                "project {} has an unusable id: {}",
                project.name, project.id
            ))
        })?;
        living.insert(slug_from_local_url(project)?, key);
    }
    let orphans = orphan_project_units(reference_dir, &living)?;
    if !orphans.units.is_empty() {
        super::units::remove_units(podman, &orphans.units, reference_dir).await?;
    }
    for marker in &orphans.markers {
        match std::fs::remove_file(marker) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    // A deleted project's copy-due tokens go with it: nothing else would
    // ever consume them (ADR 0025).
    let tokens = super::copy_due::remove_orphans(reference_dir, &living)?
        // Likewise the tokens of the members its pod was owed.
        | member_owed::remove_orphans(reference_dir, &living)?
        // And the witnesses of its copies.
        | super::copy_witness::remove_orphans(reference_dir, &living)?;
    // The blind half runs after the host-driven scan: pending deletion
    // tombstones name residue the host files cannot (review of PR #63).
    let tombstoned = remove_tombstoned_residue(podman, pool, reference_dir).await?;
    Ok(!orphans.units.is_empty() || !orphans.markers.is_empty() || tokens || tombstoned)
}

/// A deposited pod reference copy recording `identity`, switched on or off:
/// the fixture every observation test starts from, kept beside the reader
/// of that format so the two cannot drift apart.
#[cfg(test)]
pub fn write_pod_copy(reference_dir: &Path, slug: &str, identity: &str, switched_on: bool) {
    let install = if switched_on {
        "\n[Install]\nWantedBy=default.target\n"
    } else {
        ""
    };
    std::fs::write(
        reference_dir.join(catalog::project_pod_file_name(slug)),
        format!("# FadogenProject={identity}\n[Pod]\n{install}"),
    )
    .expect("write the pod reference copy");
}

/// Every Unit the projects currently have deposited, as a dashboard, a
/// project panel and the log allowlist observe them: each project's pod
/// first, then the members deposited beside it, all three carrying the
/// identity that project's `.pod` copy records (ADR 0017) and the desired
/// state its `[Install]` section says.
///
/// Derived from the host reference copies alone, no database, no PHP
/// resolution, and never `podman quadlet list`, which only exists from
/// Podman 5.6 while the floor is 5.4 (issue #146), so a broken database
/// row can never hide a running pod. A deleted project's still-deposited
/// pod is observed the same way, under the dead identity its copy records:
/// no panel claims that identity any more, so the pod shows nowhere, but it
/// stays in the log allowlist and the orphan scan is what reclaims it.
///
/// A copy that cannot name its owner is ISOLATED: an unreadable `.pod`, or
/// one carrying no identity line, drops itself and its members from the
/// observation with a warning, where failing the whole read would blind the
/// dashboard to every other, healthy project, and refuse their logs, until
/// the one damaged file is repaired (review of PR #63).
///
/// A member is only ever claimed by the pod whose name it extends, and only
/// under a role this catalog emits: the living `app` project's
/// `fadogen-app-php.container` is its PHP member, never a file of a deleted
/// `app-php` project, and a member left behind with no pod copy belongs to
/// nobody (review of PR #63).
pub fn deposited_project_units(reference_dir: &Path) -> Result<Vec<super::units::ObservableUnit>> {
    let unreadable = |e: &std::io::Error| {
        ServiceError::InitFailed(format!(
            "unreadable reference dir {}: {e}",
            reference_dir.display()
        ))
    };
    let entries = match std::fs::read_dir(reference_dir) {
        Ok(entries) => entries,
        // No reference dir: nothing was ever deposited.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(unreadable(&e)),
    };
    let mut deposited = std::collections::HashSet::new();
    let mut pod_stems = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| unreadable(&e))?;
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if let Some(stem) = name.strip_suffix(".pod") {
            // A foreign file's name must never reach a remote command line:
            // the derived service name travels unquoted on `systemctl`. The
            // member names extend this stem, so the one check covers them.
            if is_shell_safe_stem(stem) {
                pod_stems.push(stem.to_string());
            } else {
                log::warn!("[Mode] Ignoring reference file with an unsafe name: {name}");
            }
        }
        deposited.insert(name);
    }
    // The filesystem hands the directory back in its own order; the panels
    // below read top to bottom, so the projects come out alphabetically.
    pod_stems.sort();
    let mut observable = Vec::new();
    for stem in &pod_stems {
        let file = reference_dir.join(format!("{stem}.pod"));
        let content = match std::fs::read_to_string(&file) {
            Ok(content) => content,
            Err(e) => {
                log::warn!(
                    "[Mode] Pod reference copy {} unreadable, its pod is not observed: {e}",
                    file.display()
                );
                continue;
            }
        };
        let Some(identity) = recorded_identity(&content) else {
            log::warn!(
                "[Mode] Pod reference copy {} records no project, its pod is not observed",
                file.display()
            );
            continue;
        };
        let owner = |role| {
            Some(super::units::ProjectUnit {
                identity: identity.to_string(),
                role,
            })
        };
        // The deposited file itself says whether THIS pod is meant to
        // run. No identity arbitration here: a ghost pod that still runs
        // is exactly what the observation must show.
        let desired_active = content.lines().any(|line| line.trim() == "[Install]");
        observable.push(super::units::ObservableUnit {
            service: quadlet::pod_service_name(stem),
            desired_active,
            project: owner(super::units::UnitRole::Pod),
        });
        for segment in catalog::MEMBER_CONTAINER_ROLES {
            let member = format!("{stem}-{segment}");
            if !deposited.contains(&format!("{member}.container")) {
                continue;
            }
            let Some(role) = super::units::UnitRole::of_member_segment(segment) else {
                log::warn!("[Mode] Member {member} has no role to be named by, it is not observed");
                continue;
            };
            observable.push(super::units::ObservableUnit {
                service: quadlet::container_service_name(&member),
                // A member carries no `[Install]` of its own: the pod's
                // service drives it through the generator's BindsTo, so a
                // pod switched off expects its members down too.
                desired_active,
                project: owner(role),
            });
        }
    }
    Ok(observable)
}

/// The pod service of every project the reference copies record, the ones
/// no project row resolves any more included: each holds the shared network
/// while it runs.
pub fn deposited_pod_services(reference_dir: &Path) -> Result<Vec<String>> {
    Ok(deposited_project_units(reference_dir)?
        .into_iter()
        .filter(|unit| {
            unit.project
                .as_ref()
                .is_some_and(|owner| owner.role == super::units::UnitRole::Pod)
        })
        .map(|unit| unit.service)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_local_channel_blindly_removes_from_the_local_quadlet_dir() {
        use crate::infra::podman::Channel;
        use crate::infra::podman::fake::{PodmanCall, ScriptedPodman};
        let dir = tempfile::tempdir().unwrap();
        let done = || crate::infra::podman::CommandOutput {
            code: Some(0),
            ..Default::default()
        };
        let podman = ScriptedPodman::on(Channel::Local)
            .ssh_output(done()) // rm the volume file
            .ssh_output(done()); // daemon-reload

        blind_remove_identity(
            &podman,
            dir.path(),
            "ghost",
            &["fadogen-ghost-db.volume".to_string()],
        )
        .await
        .unwrap();

        assert_eq!(
            podman.calls()[0],
            PodmanCall::ssh(&[
                "rm",
                "-f",
                r#""${XDG_CONFIG_HOME:-$HOME/.config}/containers/systemd"/'fadogen-ghost-db.volume'"#,
            ])
        );
    }
    use crate::domain::projects::container_port::CONTAINER_PORT_RANGE;
    use crate::domain::projects::model::CreateProjectRequest;
    use crate::domain::services::datastore::model::ServiceType;
    use crate::domain::services::mode::engine::{php_member_user, project_mount_relabel};
    use crate::domain::units::catalog::{CacheEngine, CachePrefixes, DatabaseEngine};
    use crate::domain::units::model::{VolumeSource, test_tree};
    use sqlx::sqlite::SqlitePoolOptions;

    /// A migrated SQLite database in a temp dir, plus a reference directory.
    async fn setup() -> (tempfile::TempDir, SqlitePool, PathBuf) {
        let dir = tempfile::tempdir().expect("temp dir");
        let url = format!(
            "sqlite:{}?mode=rwc",
            dir.path().join("fadogen.sqlite").display()
        );
        let pool = SqlitePoolOptions::new()
            .max_connections(5)
            .connect(&url)
            .await
            .expect("connect temp sqlite");
        sqlx::migrate!().run(&pool).await.expect("run migrations");
        let reference_dir = dir.path().join("units");
        std::fs::create_dir_all(&reference_dir).expect("reference dir");
        (dir, pool, reference_dir)
    }

    /// Settings root the resolution reads the native php.ini from: absent
    /// by default, so every pod resolves the default PhpConfig.
    fn php_root(reference_dir: &Path) -> PathBuf {
        reference_dir.with_file_name("php-settings")
    }

    /// A real directory for a test project: the resolution skips projects
    /// whose tree is missing, so fictional paths would vanish from specs.
    fn existing_project_path(name: &str) -> String {
        let dir = std::env::temp_dir().join("fadogen-mode-tests").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        dir.to_string_lossy().into_owned()
    }
    /// A Container-mode project. Standalone ones are born switched on, like
    /// a creation through Fadogen in that mode; a project under a watched
    /// directory is born off, and so never first-deposits (ADR 0017).
    async fn create_project(
        pool: &SqlitePool,
        name: &str,
        php_version: &str,
        watched_directory_id: Option<String>,
    ) -> Project {
        let born_on = watched_directory_id.is_none();
        SqliteProjectRepository::new(pool.clone())
            .create(
                CreateProjectRequest {
                    name: name.to_string(),
                    path: existing_project_path(name),
                    watched_directory_id,
                    mode: DevMode::Container,
                    container_born_on: born_on,
                    octane: false,
                },
                &format!("https://{name}.dev.localhost"),
                php_version,
            )
            .await
            .expect("create project")
    }

    /// A watched directory row, so projects can reference it.
    async fn create_watched_directory(pool: &SqlitePool) -> String {
        crate::domain::projects::repository::SqliteWatchedDirectoryRepository::new(pool.clone())
            .create("/Users/dev/projects")
            .await
            .expect("create watched directory")
            .id
    }

    #[tokio::test]
    async fn compiled_laravel_reuses_the_pod_without_any_php_installation() {
        use crate::infra::podman::{CommandOutput, fake::ScriptedPodman};
        let (dir, pool, reference) = setup().await;
        let repo = SqliteProjectRepository::new(pool.clone());
        let root = dir.path().join("A project");
        std::fs::create_dir(&root).unwrap();
        let project = repo
            .create(
                CreateProjectRequest {
                    name: "shop".into(),
                    path: root.to_string_lossy().into_owned(),
                    watched_directory_id: None,
                    mode: DevMode::Container,
                    container_born_on: true,
                    octane: false,
                },
                "https://shop.dev.localhost",
                "8.2",
            )
            .await
            .unwrap();
        // A watcher can see the directory before the checkout is complete.
        assert!(project.runtime.is_php());
        let mut port = None;
        for (file, text, runtime, role, image, exec) in [
            (
                "Cargo.toml",
                "[dependencies]\nlaravel-rust = { version = '0.4' }",
                ProjectRuntime::LaravelRust,
                "rust",
                "docker.io/library/rust:1.100.1-trixie",
                "cargo run -- serve",
            ),
            (
                "go.mod",
                "module app\ngo 1.27\nrequire (\n go.laravel.com v0.4.0\n)",
                ProjectRuntime::LaravelGo,
                "go",
                "docker.io/library/golang:1.27.5-trixie",
                "go run .",
            ),
        ] {
            let connection = if runtime == ProjectRuntime::LaravelRust {
                "DB_CONNECTION=postgres\n"
            } else {
                ""
            };
            std::fs::write(
                root.join(".env.example"),
                format!("APP_KEY=\nAPP_URL=http://localhost:8000\n{connection}DATABASE_URL=postgres://postgres@127.0.0.1/laravel\nREDIS_URL=redis://127.0.0.1:6379\n"),
            ).unwrap();
            std::fs::write(root.join(file), text).unwrap();
            let current = repo.get_by_id(&project.id).await.unwrap();
            assert_eq!(current.runtime, runtime);
            let mut resolved = resolve_project_pods(&pool, &reference, &php_root(&reference))
                .await
                .unwrap();
            assert!(resolved.refused.is_empty());
            let pod = resolved.pods.pop().unwrap();
            assert_eq!(pod.runtime, runtime);
            assert_eq!(pod.image.reference(), image);
            assert_eq!(*port.get_or_insert(pod.container_port), pod.container_port);
            assert!(pod.schema_connection.is_none());
            assert!(!pod.octane);
            assert!(
                native_plan_inputs(&pool, &reference, &project.id)
                    .await
                    .is_err()
            );
            let units = pod.units();
            let app = units
                .iter()
                .find(|unit| unit.file_name() == format!("fadogen-shop-{role}.container"))
                .unwrap();
            let rendered = app.render();
            assert!(rendered.contains(&format!("Image={image}\n")));
            assert!(rendered.contains(&format!("Exec={exec}\n")));
            assert!(rendered.contains("Environment=SERVER_HOST=0.0.0.0\n"));
            assert!(rendered.contains("Environment=SERVER_PORT=8080\n"));
            if runtime == ProjectRuntime::LaravelGo {
                assert!(!rendered.contains("Environment=DB_CONNECTION="));
            } else {
                assert!(rendered.contains("Environment=DB_CONNECTION=postgres\n"));
            }
            assert!(
                rendered.contains(
                    "Environment=DATABASE_URL=postgres://postgres@127.0.0.1:5432/laravel\n"
                ),
                "{rendered}"
            );
            assert!(rendered.contains("Environment=REDIS_URL=redis://127.0.0.1:6379"));
            assert!(!rendered.contains("Restart=always"));
            assert!(rendered.contains("WorkingDir="));
            assert!(rendered.contains("A project"));
            assert!(!rendered.contains("PHP_") && !rendered.contains("Secret="));
            assert!(
                units
                    .iter()
                    .all(|u| !u.file_name().ends_with("-php.container"))
            );
            assert!(units[0].render().contains(&format!(
                "PublishPort=127.0.0.1:{}:8080",
                pod.container_port
            )));
            let stale = catalog::project_stale_member_units(&pod.spec());
            for unit in &units {
                assert!(catalog::file_belongs_to_project("shop", &unit.file_name()));
                assert_eq!(
                    catalog::project_slug_of_file(&unit.file_name()),
                    Some("shop")
                );
                assert!(!stale.iter().any(|old| old.file_name() == unit.file_name()));
            }
            assert!(
                stale
                    .iter()
                    .any(|old| old.file_name() == "fadogen-shop-php.container")
            );
            let podman = ScriptedPodman::new()
                .ssh_output(CommandOutput {
                    code: Some(1),
                    ..Default::default()
                })
                .ssh_output(CommandOutput {
                    code: Some(0),
                    ..Default::default()
                });
            assert_eq!(
                compiled_server_ready(&podman, &current).await.unwrap(),
                Some(false)
            );
            assert_eq!(
                compiled_server_ready(&podman, &current).await.unwrap(),
                Some(true)
            );
            assert!(!root.join(".env").exists());
            assert!(seed_compiled_env(&pod).unwrap());
            let original = std::fs::read_to_string(root.join(".env")).unwrap();
            assert!(original.contains("APP_KEY=base64:"));
            assert!(original.contains("APP_URL=https://shop.dev.localhost"));
            assert!(!seed_compiled_env(&pod).unwrap());
            assert_eq!(
                original,
                std::fs::read_to_string(root.join(".env")).unwrap()
            );
            std::fs::remove_file(root.join(".env")).unwrap();
            std::fs::remove_file(root.join(file)).unwrap();
            let build_file = catalog::project_build_file_name("shop", &pod.volume_key);
            assert!(units.iter().any(|u| u.file_name() == build_file));
            std::fs::write(reference.join(&build_file), "").unwrap();
            let missing = resolve_project_pods(&pool, &reference, &php_root(&reference))
                .await
                .unwrap();
            assert!(missing.pods.is_empty());
            assert_eq!(missing.refused.len(), 1);
            std::fs::remove_file(reference.join(build_file)).unwrap();
        }
    }

    #[tokio::test]
    async fn resolves_slug_php_port_and_units_from_the_database() {
        let (_dir, pool, reference_dir) = setup().await;
        php_repo::set_default_php_version(&pool, "8.4")
            .await
            .unwrap();
        let created = create_project(&pool, "myapp", VERSION_DEFAULT, None).await;

        let pods = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
            .await
            .unwrap()
            .pods;

        assert_eq!(pods.len(), 1);
        let pod = &pods[0];
        // The slug comes from the hostname of the local URL, not the name.
        assert_eq!(pod.slug, "myapp");
        assert_eq!(pod.path, Path::new(&existing_project_path("myapp")));
        // The `default` sentinel resolved to the concrete default version.
        assert_eq!(pod.php_version, "8.4");
        assert_eq!(pod.image.tag, "8.4.28-frankenphp-v5.2.4");
        // The port was allocated in the high range and persisted (ADR 0014).
        assert!(CONTAINER_PORT_RANGE.contains(&pod.container_port));
        let persisted = SqliteProjectRepository::new(pool.clone())
            .get_by_id(&created.id)
            .await
            .unwrap()
            .container_port;
        assert_eq!(persisted, Some(pod.container_port));
        // The Units are the project's pod and its member.
        let names: Vec<String> = pod.units().iter().map(Quadlet::file_name).collect();
        assert_eq!(names, ["fadogen-myapp.pod", "fadogen-myapp-php.container"]);
        assert_eq!(pod.pod_service(), "fadogen-myapp-pod.service");
    }

    #[tokio::test]
    async fn webroot_resolution_tracks_the_project_directory_layout() {
        let (dir, pool, reference_dir) = setup().await;
        let tree = dir.path().join("My Projects/root-app");
        std::fs::create_dir_all(&tree).unwrap();
        std::fs::write(tree.join("index.php"), "<?php echo 'root';").unwrap();
        let project = SqliteProjectRepository::new(pool.clone())
            .create(
                CreateProjectRequest {
                    name: "root-app".into(),
                    path: tree.to_string_lossy().into_owned(),
                    watched_directory_id: None,
                    mode: DevMode::Container,
                    container_born_on: false,
                    octane: false,
                },
                "https://root-app.dev.localhost",
                "8.4",
            )
            .await
            .unwrap();
        // The bulk resolution only births a pod a gesture asked for
        // (ADR 0017).
        SqliteProjectRepository::new(pool.clone())
            .set_container_born_on(&project.id, true)
            .await
            .unwrap();

        // A file named public is not a document-root directory.
        for public_file in [false, true] {
            if public_file {
                std::fs::write(tree.join("public"), "not a directory").unwrap();
            }
            let pods = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
                .await
                .unwrap()
                .pods;
            let php = catalog::project_php(&pods[0].spec()).unwrap();
            let root = php
                .environment
                .iter()
                .find(|env| env.key == "CADDY_SERVER_ROOT")
                .unwrap();
            assert_eq!(
                root.value,
                format!("\"{}\"", Platform::current().machine_path(&tree).unwrap())
            );
            mark_applied(&reference_dir, &pods[0]).unwrap();
            assert!(pods_needing_reconciliation(&pods, &reference_dir).is_empty());
        }

        std::fs::remove_file(tree.join("public")).unwrap();
        std::fs::create_dir(tree.join("public")).unwrap();
        std::fs::write(tree.join("public/index.php"), "<?php echo 'public';").unwrap();
        // The next single-project gesture reads the changed layout again.
        let pod = resolve_project_pod(
            &pool,
            &php_root(&reference_dir),
            &reference_dir,
            &project.id,
            true,
            None,
            NativeBuilds::all_served(),
        )
        .await
        .unwrap();
        let php = catalog::project_php(&pod.spec()).unwrap();
        let root = php
            .environment
            .iter()
            .find(|env| env.key == "CADDY_SERVER_ROOT")
            .unwrap();
        assert_eq!(
            root.value,
            format!(
                "\"{}\"",
                Platform::current()
                    .machine_path(&tree.join("public"))
                    .unwrap()
            )
        );
        assert_eq!(pods_needing_reconciliation(&[pod], &reference_dir).len(), 1);
    }

    #[tokio::test]
    async fn user_php_settings_reach_the_resolved_pod() {
        // A memory_limit raised in native mode survives the switch
        // (issue #56): the resolution reads the version's php.ini under the
        // injected settings root, and the PHP member derives its PHP_*
        // variables from it. Without any php.ini, the defaults apply.
        let (_dir, pool, reference_dir) = setup().await;
        php_repo::set_default_php_version(&pool, "8.4")
            .await
            .unwrap();
        create_project(&pool, "phpini", "8.4", None).await;

        let root = php_root(&reference_dir);
        // The platform-aware join, so the fixture exercises the production
        // layout everywhere (Windows prefixes the version with `php`).
        let version_dir = crate::infra::paths::php_config_dir_in(&root, "8.4");
        std::fs::create_dir_all(&version_dir).unwrap();
        std::fs::write(
            version_dir.join("php.ini"),
            "memory_limit=512M\nupload_max_filesize=128M\n",
        )
        .unwrap();

        let pods = resolve_project_pods(&pool, &reference_dir, &root)
            .await
            .unwrap()
            .pods;
        assert_eq!(pods[0].php_config.memory_limit, 512);
        assert_eq!(pods[0].php_config.upload_max_filesize, 128);
        let rendered = pods[0]
            .units()
            .iter()
            .map(crate::domain::units::quadlet::Quadlet::render)
            .collect::<String>();
        assert!(
            rendered.contains("Environment=PHP_MEMORY_LIMIT=512M\n"),
            "missing derived PHP_MEMORY_LIMIT in:\n{rendered}"
        );
    }

    #[tokio::test]
    async fn desired_state_is_preserved_from_the_host_reference_copy() {
        // The [Install] section of the deposited pod file IS the desired
        // state (ADR 0017): a redeposit must preserve what the reference
        // copy says, never re-derive it from the database.
        let (_dir, pool, reference_dir) = setup().await;
        php_repo::set_default_php_version(&pool, "8.4")
            .await
            .unwrap();
        let kept_on = create_project(&pool, "kept-on", "8.4", None).await;
        let kept_off = create_project(&pool, "kept-off", "8.4", None).await;
        std::fs::write(
            reference_dir.join("fadogen-kept-on.pod"),
            format!(
                "# FadogenProject={}\n[Pod]\nPodName=fadogen-kept-on\n\n[Install]\nWantedBy=default.target\n",
                volume_key(&kept_on.id).unwrap()
            ),
        )
        .unwrap();
        std::fs::write(
            reference_dir.join("fadogen-kept-off.pod"),
            format!(
                "# FadogenProject={}\n[Pod]\nPodName=fadogen-kept-off\n",
                volume_key(&kept_off.id).unwrap()
            ),
        )
        .unwrap();

        let pods = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
            .await
            .unwrap()
            .pods;

        let by_slug = |slug: &str| pods.iter().find(|p| p.slug == slug).unwrap();
        assert!(by_slug("kept-on").enabled);
        assert!(!by_slug("kept-off").enabled);
    }

    #[tokio::test]
    async fn a_ghost_copy_of_a_reused_slug_never_hands_over_its_desired_state() {
        // A project deleted in Native mode leaves its reference files until
        // the next Container reconciliation; a new project reusing the
        // freed hostname must not inherit the ghost's [Install], the
        // deposited file pins the project identity (# FadogenProject=<key>),
        // and a copy carrying another identity (or none) reads as
        // never-deposited: the birth rule applies (review of PR #63).
        let (_dir, pool, reference_dir) = setup().await;
        php_repo::set_default_php_version(&pool, "8.4")
            .await
            .unwrap();
        let watched = create_watched_directory(&pool).await;
        let reborn = create_project(&pool, "reborn", "8.4", Some(watched)).await;
        // The ghost was switched ON under another identity.
        std::fs::write(
            reference_dir.join("fadogen-reborn.pod"),
            "# FadogenProject=deadbeef\n[Pod]\nPodName=fadogen-reborn\n\n[Install]\nWantedBy=default.target\n",
        )
        .unwrap();

        // The ghost's copy is not THIS project's: it records no desired
        // state for it, so nothing is owed and no pod is resolved.
        let pods = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
            .await
            .unwrap()
            .pods;
        assert!(pods.is_empty());
        assert!(
            !project_is_switched_on(
                &reference_dir,
                "reborn",
                &volume_key(&reborn.id).expect("usable id"),
            )
            .unwrap(),
            "the ghost's [Install] belongs to the ghost"
        );

        // Its own birth gesture is what births it, on, and from its own
        // intent alone.
        SqliteProjectRepository::new(pool.clone())
            .set_container_born_on(&reborn.id, true)
            .await
            .unwrap();
        let pods = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
            .await
            .unwrap()
            .pods;
        assert!(pods.iter().find(|p| p.slug == "reborn").unwrap().enabled);
    }

    #[tokio::test]
    async fn orphan_removal_reclaims_a_living_slug_held_by_a_ghost_identity() {
        // The ghost files of a deleted project whose slug a living project
        // reuses: same names, other identity. The `.pod` identity line
        // arbitrates, a living slug whose deposited pod carries another
        // key loses the whole file family to the orphan removal, and the
        // living project deposits its own files afterwards (review of
        // PR #63).
        let (_dir, pool, reference_dir) = setup().await;
        let reborn = create_project(&pool, "reborn", "8.4", None).await;
        let living_key = volume_key(&reborn.id).expect("usable id");
        std::fs::write(
            reference_dir.join("fadogen-reborn.pod"),
            "# FadogenProject=deadbeef\n[Pod]\nPodName=fadogen-reborn\n\n[Install]\nWantedBy=default.target\n",
        )
        .unwrap();
        std::fs::write(
            reference_dir.join("fadogen-reborn-php.container"),
            "[Container]\n",
        )
        .unwrap();
        std::fs::write(
            reference_dir.join("fadogen-reborn-deadbeef-mariadb11-data.volume"),
            "[Volume]\n",
        )
        .unwrap();
        std::fs::write(reference_dir.join("fadogen-reborn.applied"), "#").unwrap();
        // A volume already keyed by the living identity survives.
        let living_volume = format!("fadogen-reborn-{living_key}-mariadb11-data.volume");
        std::fs::write(reference_dir.join(&living_volume), "[Volume]\n").unwrap();
        let podman = crate::infra::podman::fake::ScriptedPodman::new()
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(0),
                ..Default::default()
            })
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(0),
                ..Default::default()
            })
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(0),
                ..Default::default()
            });

        let removed = remove_orphan_project_units(&podman, &pool, &reference_dir)
            .await
            .unwrap();

        assert!(removed);
        for name in [
            "fadogen-reborn.pod",
            "fadogen-reborn-php.container",
            "fadogen-reborn-deadbeef-mariadb11-data.volume",
            "fadogen-reborn.applied",
        ] {
            assert!(!reference_dir.join(name).exists(), "{name} must be gone");
        }
        assert!(reference_dir.join(&living_volume).is_file());
    }

    #[tokio::test]
    async fn blind_removal_reclaims_remote_residue_without_any_host_file() {
        // A first deposit stranded remote Quadlets before ANY host
        // reference copy was written, then the project was deleted, its
        // deletion tombstone is the only trace: every catalog shape for
        // that identity is stopped and removed remotely, and the tombstone
        // is consumed (review of PR #63).
        let (_dir, pool, reference_dir) = setup().await;
        write_deletion_tombstone(&reference_dir, "goneblind", "deadbeef").unwrap();
        let podman = crate::infra::podman::fake::ScriptedPodman::new()
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(5),
                ..Default::default()
            }) // stop of the pod service: not loaded, tolerated
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(0),
                ..Default::default()
            }) // rm -f of every catalog shape
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(0),
                ..Default::default()
            }); // daemon-reload

        let removed = remove_orphan_project_units(&podman, &pool, &reference_dir)
            .await
            .unwrap();

        assert!(removed);
        assert!(!reference_dir.join("fadogen-goneblind.tombstone").exists());
        let calls = podman.calls();
        assert_eq!(calls.len(), 3);
        assert_eq!(
            calls[0],
            crate::infra::podman::fake::PodmanCall::ssh(&[
                "systemctl",
                "--user",
                "stop",
                "fadogen-goneblind-pod.service",
            ])
        );
        match &calls[1] {
            crate::infra::podman::fake::PodmanCall::Ssh { command, .. } => {
                assert_eq!(command[0], "rm");
                assert!(
                    command
                        .iter()
                        .any(|arg| arg.contains("fadogen-goneblind.pod"))
                );
                assert!(
                    command
                        .iter()
                        .any(|arg| arg.contains("fadogen-goneblind-php.container"))
                );
                assert!(
                    command
                        .iter()
                        .any(|arg| arg.contains("fadogen-goneblind-deadbeef-mariadb11-data.volume"))
                );
            }
            other => panic!("expected an ssh rm, got {other:?}"),
        }
        assert_eq!(
            calls[2],
            crate::infra::podman::fake::PodmanCall::ssh(&["systemctl", "--user", "daemon-reload"])
        );
    }

    #[tokio::test]
    async fn orphan_removal_reclaims_a_living_slug_family_without_a_pod_copy() {
        // A deleted project's partial deposit left member copies but no
        // `.pod`, and a NEW project reuses the hostname: without the
        // identity bearer the family cannot prove its owner, and
        // preserving it would let the next deposit adopt the old workload.
        // Reclaimed conservatively, a living project's own partial
        // residue is redeposited whole by its next rollout (review of
        // PR #63).
        let (_dir, pool, reference_dir) = setup().await;
        create_project(&pool, "reclaimed", "8.4", None).await;
        std::fs::write(
            reference_dir.join("fadogen-reclaimed-php.container"),
            "[Container]\n",
        )
        .unwrap();
        let podman = crate::infra::podman::fake::ScriptedPodman::new()
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(0),
                ..Default::default()
            })
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(0),
                ..Default::default()
            })
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(0),
                ..Default::default()
            });

        let removed = remove_orphan_project_units(&podman, &pool, &reference_dir)
            .await
            .unwrap();

        assert!(removed);
        assert!(
            !reference_dir
                .join("fadogen-reclaimed-php.container")
                .exists()
        );
    }

    #[tokio::test]
    async fn orphan_removal_reclaims_members_left_without_a_pod_copy() {
        // A partial deposit can land member copies while the pod file
        // failed and was repaired away: once the project row is deleted,
        // the residue has NO `.pod` copy and a scan keyed on pods alone
        // would report a clean sweep forever. Any catalog-shaped file names
        // the orphan slug (review of PR #63).
        let (_dir, pool, reference_dir) = setup().await;
        std::fs::write(
            reference_dir.join("fadogen-gonemember-php.container"),
            "[Container]\n",
        )
        .unwrap();
        std::fs::write(
            reference_dir.join("fadogen-gonemember-deadbeef-mariadb11-data.volume"),
            "[Volume]\n",
        )
        .unwrap();
        let podman = crate::infra::podman::fake::ScriptedPodman::new()
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(0),
                ..Default::default()
            })
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(0),
                ..Default::default()
            })
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(0),
                ..Default::default()
            });

        let removed = remove_orphan_project_units(&podman, &pool, &reference_dir)
            .await
            .unwrap();

        assert!(removed);
        assert!(
            !reference_dir
                .join("fadogen-gonemember-php.container")
                .exists()
        );
        assert!(
            !reference_dir
                .join("fadogen-gonemember-deadbeef-mariadb11-data.volume")
                .exists()
        );
    }

    #[tokio::test]
    async fn a_first_deposit_follows_the_durable_birth_flag_alone() {
        // No reference copy: first deposit. The durable flag IS the intent
        // a gesture recorded, a project the gesture switched OFF is
        // resolved off, one it switched ON is resolved on, and a project
        // no gesture ever touched is not resolved at all: the app never
        // births a pod by itself (ADR 0017, ADR 0025).
        let (_dir, pool, reference_dir) = setup().await;
        php_repo::set_default_php_version(&pool, "8.4")
            .await
            .unwrap();
        let watched = create_watched_directory(&pool).await;
        create_project(&pool, "detected", "8.4", Some(watched.clone())).await;
        let standalone = create_project(&pool, "standalone", "8.4", None).await;
        let repo = SqliteProjectRepository::new(pool.clone());
        repo.set_container_born_on(&standalone.id, true)
            .await
            .expect("record the birth gesture");
        let fadogenborn = repo
            .create(
                CreateProjectRequest {
                    name: "fadogenborn".to_string(),
                    path: existing_project_path("fadogenborn"),
                    watched_directory_id: Some(watched),
                    mode: DevMode::Container,
                    container_born_on: false,
                    octane: false,
                },
                "https://fadogenborn.dev.localhost",
                "8.4",
            )
            .await
            .expect("create project");
        // The birth gesture is the flag's only writer and bumps the
        // revision: a flag without a revision no longer exists (review of
        // PR #63).
        repo.set_container_born_on(&fadogenborn.id, true)
            .await
            .expect("record the birth gesture");

        let pods = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
            .await
            .unwrap()
            .pods;

        // "detected" carries no gesture and no copy: nothing is owed for
        // it, and no port is allocated behind the user's back.
        assert!(pods.iter().all(|pod| pod.slug != "detected"));
        let by_slug = |slug: &str| pods.iter().find(|p| p.slug == slug).unwrap();
        assert!(by_slug("standalone").enabled);
        assert!(by_slug("fadogenborn").enabled);
    }

    #[tokio::test]
    async fn resolves_a_single_project_pod_with_the_desired_state_forced() {
        // The toggle IS the desired-state gesture (ADR 0017): the single
        // resolution takes the target state instead of reading the reference
        // copy, so the rendered pod drops (or gains) its [Install] section
        // even when the copy still records the opposite.
        let (_dir, pool, reference_dir) = setup().await;
        php_repo::set_default_php_version(&pool, "8.4")
            .await
            .unwrap();
        let created = create_project(&pool, "solo", "8.4", None).await;
        std::fs::write(
            reference_dir.join("fadogen-solo.pod"),
            "[Pod]\nPodName=fadogen-solo\n\n[Install]\nWantedBy=default.target\n",
        )
        .unwrap();

        let pod = resolve_project_pod(
            &pool,
            &php_root(&reference_dir),
            &reference_dir,
            &created.id,
            false,
            None,
            NativeBuilds::all_served(),
        )
        .await
        .unwrap();

        assert_eq!(pod.slug, "solo");
        assert!(!pod.enabled);
        // The rendered pod follows the forced state, not the copy.
        let rendering = pod
            .units()
            .iter()
            .map(Quadlet::render)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(!rendering.contains("[Install]"));
        // The port was allocated and persisted like the bulk resolution does.
        assert!(CONTAINER_PORT_RANGE.contains(&pod.container_port));

        let pod = resolve_project_pod(
            &pool,
            &php_root(&reference_dir),
            &reference_dir,
            &created.id,
            true,
            None,
            NativeBuilds::all_served(),
        )
        .await
        .unwrap();
        assert!(pod.enabled);
        assert!(pod.units()[0].render().contains("[Install]"));
    }

    #[tokio::test]
    async fn a_single_resolution_of_a_missing_tree_is_an_error_not_a_skip() {
        // The bulk resolution skips a stale row so one broken project cannot
        // block a whole switch; the toggle targets that very project, so the
        // same condition must surface as an error the user can read.
        let (_dir, pool, reference_dir) = setup().await;
        php_repo::set_default_php_version(&pool, "8.4")
            .await
            .unwrap();
        let ghost = create_project(&pool, "solo-ghost", "8.4", None).await;
        std::fs::remove_dir_all(&ghost.path).unwrap();

        let err = resolve_project_pod(
            &pool,
            &php_root(&reference_dir),
            &reference_dir,
            &ghost.id,
            true,
            None,
            NativeBuilds::all_served(),
        )
        .await
        .expect_err("a missing tree refuses the single resolution");
        assert!(matches!(err, ServiceError::InvalidInput(d) if d.contains("solo-ghost")));
    }

    #[tokio::test]
    async fn a_php_version_without_frankenphp_image_is_refused_alone() {
        // 8.2 is installable natively but serversideup publishes no
        // FrankenPHP variant for it: that project alone is refused, with a
        // clear error under its id, and every other pod still resolves and
        // runs (ADR 0025).
        let (_dir, pool, reference_dir) = setup().await;
        php_repo::set_default_php_version(&pool, "8.4")
            .await
            .unwrap();
        let legacy = create_project(&pool, "legacy", "8.2", None).await;
        create_project(&pool, "modern", "8.4", None).await;

        let resolved = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
            .await
            .expect("the loop survives one project's refusal");

        assert_eq!(
            resolved
                .pods
                .iter()
                .map(|pod| pod.slug.as_str())
                .collect::<Vec<_>>(),
            ["modern"],
            "every other pod still resolves"
        );
        let (refused_id, failure) = resolved
            .refused
            .first()
            .expect("the refusal is recorded under its project");
        assert_eq!(refused_id, &legacy.id);
        assert!(matches!(
            failure,
            ServiceError::NoFrankenphpImage { name, version }
                if name == "legacy" && version == "8.2"
        ));
    }

    #[tokio::test]
    async fn an_unreadable_reference_copy_refuses_its_project_alone() {
        // The reference copy is the source of truth for the desired state:
        // treating a read failure as never-deposited would re-derive the
        // state and silently rewrite the copy. Only NotFound means that.
        let (_dir, pool, reference_dir) = setup().await;
        php_repo::set_default_php_version(&pool, "8.4")
            .await
            .unwrap();
        create_project(&pool, "myapp", "8.4", None).await;
        // A directory under the pod file's name: readable as a path, not as
        // a file, any error but NotFound must surface.
        std::fs::create_dir(reference_dir.join("fadogen-myapp.pod")).unwrap();

        let resolved = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
            .await
            .expect("the loop survives one project's refusal");
        assert!(resolved.pods.is_empty());
        let (_, failure) = resolved.refused.first().expect("refusal recorded");
        assert!(matches!(failure, ServiceError::InitFailed(d) if d.contains("fadogen-myapp.pod")));
    }

    #[tokio::test]
    async fn a_project_whose_tree_is_missing_is_skipped_not_blocking() {
        // A stale database row must not block the whole switch, and the
        // probe must never receive a dead path (it would recreate the
        // directory through the bind mount).
        let (_dir, pool, reference_dir) = setup().await;
        php_repo::set_default_php_version(&pool, "8.4")
            .await
            .unwrap();
        create_project(&pool, "alive", "8.4", None).await;
        let ghost = create_project(&pool, "ghost", "8.4", None).await;
        std::fs::remove_dir_all(&ghost.path).unwrap();

        let pods = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
            .await
            .unwrap()
            .pods;
        assert_eq!(pods.len(), 1);
        assert_eq!(pods[0].slug, "alive");
    }

    #[test]
    fn the_reconciliation_gesture_consumes_both_tokens_only_after_a_success() {
        // The "Reconcile the containers" action replaces the global switch,
        // the only gesture that ever cleared the inventory-unread token: it
        // consumes both durable Machine tokens when the pass settles
        // without a failure, and keeps both after one, a stale token only
        // re-schedules idempotent gestures, where a consumed one would
        // strand a pod the failure left down (issue #67, ADR 0025).
        let dir = tempfile::tempdir().expect("temp dir");
        let reference_dir = dir.path();
        let mark_both = || {
            mark_inventory_unread(reference_dir).unwrap();
            mark_machine_boot_pending(reference_dir).unwrap();
        };

        // A failed pass keeps both.
        mark_both();
        settle_machine_tokens(reference_dir, false, true).unwrap();
        assert!(inventory_unread(reference_dir).unwrap());
        assert!(machine_boot_pending(reference_dir).unwrap());

        // A launch that settled cleanly consumes the boot token alone: the
        // inventory-unread token asks for the user's own gesture.
        settle_machine_tokens(reference_dir, true, false).unwrap();
        assert!(inventory_unread(reference_dir).unwrap());
        assert!(!machine_boot_pending(reference_dir).unwrap());

        // The gesture that settled cleanly consumes both.
        mark_both();
        settle_machine_tokens(reference_dir, true, true).unwrap();
        assert!(!inventory_unread(reference_dir).unwrap());
        assert!(!machine_boot_pending(reference_dir).unwrap());
    }

    #[tokio::test]
    async fn a_never_deposited_project_without_a_gesture_is_not_resolved() {
        // The bulk resolution never first-deposits a pod no gesture asked
        // for: the desired state of a never-deposited project comes from a
        // user gesture (ADR 0017), and no port is allocated behind the
        // user's back.
        let (_dir, pool, reference_dir) = setup().await;
        php_repo::set_default_php_version(&pool, "8.4")
            .await
            .unwrap();
        let deposited = create_project(&pool, "deposited", "8.4", None).await;
        let fresh = create_project(&pool, "fresh", "8.4", None).await;
        // An explicit OFF gesture on a copy-less project: the durable flag
        // is the latest intent, and nothing is owed for it.
        SqliteProjectRepository::new(pool.clone())
            .set_container_born_on(&fresh.id, false)
            .await
            .unwrap();
        std::fs::write(
            reference_dir.join("fadogen-deposited.pod"),
            format!(
                "# FadogenProject={}\n[Pod]\nPodName=fadogen-deposited\n\n[Install]\nWantedBy=default.target\n",
                volume_key(&deposited.id).unwrap()
            ),
        )
        .unwrap();

        let pods = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
            .await
            .unwrap()
            .pods;
        assert_eq!(pods.len(), 1);
        assert_eq!(pods[0].slug, "deposited");
        assert!(pods[0].enabled);
        // The fresh project got no port allocated.
        let fresh = SqliteProjectRepository::new(pool.clone())
            .get_by_id(&fresh.id)
            .await
            .unwrap();
        assert_eq!(fresh.container_port, None);
    }

    #[tokio::test]
    async fn an_unusable_local_url_surfaces_as_an_error_not_a_panic() {
        // The emitter asserts slug shell-safety in every build; database
        // content must be validated before it reaches that assertion.
        let (_dir, pool, reference_dir) = setup().await;
        php_repo::set_default_php_version(&pool, "8.4")
            .await
            .unwrap();
        SqliteProjectRepository::new(pool.clone())
            .create(
                CreateProjectRequest {
                    name: "weird".into(),
                    path: existing_project_path("weird"),
                    watched_directory_id: None,
                    mode: DevMode::Container,
                    container_born_on: false,
                    octane: false,
                },
                "https://Weird_Url.example.com",
                "8.4",
            )
            .await
            .unwrap();

        let resolved = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
            .await
            .expect("the loop survives one project's refusal");
        assert!(resolved.pods.is_empty());
        let (_, failure) = resolved.refused.first().expect("refusal recorded");
        assert!(matches!(failure, ServiceError::InvalidInput(d) if d.contains("local URL")));
    }

    #[tokio::test]
    async fn deposited_pod_services_name_every_pod_the_copies_record() {
        // A pod no project row resolves any more still holds the shared
        // network: the copies name it, members left aside.
        let (_dir, _pool, reference_dir) = setup().await;
        write_pod_copy(&reference_dir, "blog", "a1b2c3d4", true);
        write_pod_copy(&reference_dir, "ghost", "e5f6a7b8", false);
        std::fs::write(reference_dir.join("fadogen-blog-php.container"), "").unwrap();

        assert_eq!(
            deposited_pod_services(&reference_dir).unwrap(),
            ["fadogen-blog-pod.service", "fadogen-ghost-pod.service"]
        );
    }

    #[tokio::test]
    async fn observed_units_derive_from_the_reference_copies_alone() {
        // The observation needs no database and no PHP resolution: every
        // deposited `.pod` yields its pod service, the members deposited
        // beside it follow, and a broken project row can never hide a
        // running pod. A file of neither shape is not a Unit of a project.
        let (_dir, _pool, reference_dir) = setup().await;
        write_pod_copy(&reference_dir, "deposited", "a1b2c3d4", true);
        write_pod_copy(&reference_dir, "legacy", "e5f6a7b8", true);
        std::fs::write(reference_dir.join("fadogen-deposited-php.container"), "").unwrap();
        std::fs::write(reference_dir.join("mailpit.container"), "").unwrap();
        std::fs::write(
            reference_dir.join("fadogen-deposited-a1b2c3d4-redis-data.volume"),
            "",
        )
        .unwrap();

        let units = deposited_project_units(&reference_dir).unwrap();

        assert_eq!(
            super::super::units::observed(&units),
            [
                ("fadogen-deposited-pod.service", Some("a1b2c3d4"), true),
                ("fadogen-deposited-php.service", Some("a1b2c3d4"), true),
                ("fadogen-legacy-pod.service", Some("e5f6a7b8"), true),
            ]
        );
    }

    #[test]
    fn deposited_units_of_a_missing_reference_dir_are_none() {
        let units = deposited_project_units(Path::new("/nonexistent/fadogen-tests")).unwrap();
        assert!(units.is_empty());
    }

    #[test]
    fn a_member_is_claimed_by_the_pod_whose_name_it_extends() {
        // `fadogen-app-php.container` is the living `app` project's PHP
        // member, never a file of an `app-php` project, whose own PHP
        // member is `fadogen-app-php-php.container` (review of PR #63).
        let dir = tempfile::tempdir().unwrap();
        let reference_dir = dir.path();
        write_pod_copy(reference_dir, "app", "a1b2c3d4", true);
        write_pod_copy(reference_dir, "app-php", "e5f6a7b8", true);
        std::fs::write(reference_dir.join("fadogen-app-php.container"), "").unwrap();
        std::fs::write(reference_dir.join("fadogen-app-php-php.container"), "").unwrap();

        let units = deposited_project_units(reference_dir).unwrap();

        assert_eq!(
            super::super::units::observed(&units),
            [
                ("fadogen-app-pod.service", Some("a1b2c3d4"), true),
                ("fadogen-app-php.service", Some("a1b2c3d4"), true),
                ("fadogen-app-php-pod.service", Some("e5f6a7b8"), true),
                ("fadogen-app-php-php.service", Some("e5f6a7b8"), true),
            ]
        );
        // Each carries the part it plays, so a panel names it and finds its
        // pod without re-deriving the generator's service suffix.
        let roles: Vec<super::super::units::UnitRole> = units
            .iter()
            .map(|observable| {
                observable
                    .project
                    .as_ref()
                    .expect("a deposited Unit belongs to a project")
                    .role
            })
            .collect();
        assert_eq!(
            roles,
            [
                super::super::units::UnitRole::Pod,
                super::super::units::UnitRole::Php,
                super::super::units::UnitRole::Pod,
                super::super::units::UnitRole::Php,
            ]
        );
    }

    #[test]
    fn a_reference_file_with_an_unsafe_name_never_reaches_the_remote_shell() {
        // Fadogen only ever writes shell-safe names, but the reference dir is a
        // plain directory: a foreign file must not put its name on a remote
        // command line (`systemctl stop <name>` travels unquoted). It is
        // ignored everywhere, by the observation and the orphan removal.
        let dir = tempfile::tempdir().unwrap();
        let reference_dir = dir.path();
        write_pod_copy(reference_dir, "evil name", "a1b2c3d4", true);
        write_pod_copy(reference_dir, "safe", "e5f6a7b8", true);

        let units = deposited_project_units(reference_dir).unwrap();
        assert_eq!(
            super::super::units::observed(&units),
            [("fadogen-safe-pod.service", Some("e5f6a7b8"), true)]
        );

        let orphans =
            orphan_project_units(reference_dir, &std::collections::HashMap::new()).unwrap();
        let names: Vec<String> = orphans.units.iter().map(Quadlet::file_name).collect();
        assert_eq!(names, ["fadogen-safe.pod"]);
    }

    #[test]
    fn orphan_units_derive_from_the_pod_stems_and_the_emitted_shapes() {
        // A deleted project's volume_key is no longer in the database: the
        // orphan slugs derive from the reference `.pod` stems, and every
        // file is attributed by the shapes the catalog actually emits,
        // a plain `fadogen-app-` prefix match would swallow the files of the
        // living `app-db` project (review of PR #59).
        let dir = tempfile::tempdir().unwrap();
        let reference_dir = dir.path();
        for name in [
            "fadogen-app.pod",
            "fadogen-app-php.container",
            "fadogen-app-aaaa1111-mariadb11-data.volume",
            "fadogen-app.applied",
            "fadogen-app-db-php.container",
            "fadogen-app-db.applied",
            "mailpit.container",
            "fadogen.network",
        ] {
            std::fs::write(reference_dir.join(name), "").unwrap();
        }
        std::fs::write(
            reference_dir.join("fadogen-app-db.pod"),
            "# FadogenProject=bbbb2222\n[Pod]\n",
        )
        .unwrap();
        let living: std::collections::HashMap<String, String> =
            [("app-db".to_string(), "bbbb2222".to_string())].into();

        let orphans = orphan_project_units(reference_dir, &living).unwrap();

        // Removal order per slug: pod first, then volumes, then containers,
        // the removal stops in reverse, members before their pod.
        let names: Vec<String> = orphans.units.iter().map(Quadlet::file_name).collect();
        assert_eq!(
            names,
            [
                "fadogen-app.pod",
                "fadogen-app-aaaa1111-mariadb11-data.volume",
                "fadogen-app-php.container",
            ]
        );
        assert_eq!(
            orphans.markers,
            vec![reference_dir.join("fadogen-app.applied")]
        );
    }

    #[test]
    fn orphan_units_never_swallow_a_living_member_behind_a_longer_orphan_slug() {
        // `fadogen-app-php.container` is the living `app` project's PHP member,
        // not a file of the deleted `app-php` project: a longest-slug prefix
        // rule would attribute it to the longer orphan and tear the living
        // project down (review of PR #63). Attribution follows the shapes
        // the catalog emits, a `.pod` carries the bare slug, a member
        // carries a known role, a volume a key and an engine, and a file a
        // living slug can own is never removed.
        let dir = tempfile::tempdir().unwrap();
        let reference_dir = dir.path();
        for name in [
            "fadogen-app-php.container",
            "fadogen-app.applied",
            "fadogen-app-php.pod",
            "fadogen-app-php-php.container",
            "fadogen-app-php.applied",
        ] {
            std::fs::write(reference_dir.join(name), "").unwrap();
        }
        std::fs::write(
            reference_dir.join("fadogen-app.pod"),
            "# FadogenProject=aaaa1111\n[Pod]\n",
        )
        .unwrap();
        let living: std::collections::HashMap<String, String> =
            [("app".to_string(), "aaaa1111".to_string())].into();

        let orphans = orphan_project_units(reference_dir, &living).unwrap();

        let names: Vec<String> = orphans.units.iter().map(Quadlet::file_name).collect();
        assert_eq!(
            names,
            ["fadogen-app-php.pod", "fadogen-app-php-php.container"]
        );
        assert_eq!(
            orphans.markers,
            vec![reference_dir.join("fadogen-app-php.applied")]
        );
    }

    #[tokio::test]
    async fn orphan_removal_stops_removes_the_files_and_cleans_the_markers() {
        // A project deleted while its Units were deposited leaves a pod that
        // keeps running, holds its published port and comes back at every
        // Machine boot: the reconciliation removes the orphan files, the
        // named volumes in the Machine survive, only the Unit files go
        // (ADR 0017), and the host-side applied marker with them.
        let (_dir, pool, reference_dir) = setup().await;
        for (name, content) in [
            ("fadogen-ghost.pod", "[Pod]\n"),
            ("fadogen-ghost-php.container", "[Container]\n"),
            ("fadogen-ghost-aaaa1111-mariadb11-data.volume", "[Volume]\n"),
            ("fadogen-ghost.applied", "# config"),
        ] {
            std::fs::write(reference_dir.join(name), content).unwrap();
        }
        let podman = crate::infra::podman::fake::ScriptedPodman::new()
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(0),
                ..Default::default()
            }) // stop
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(0),
                ..Default::default()
            }) // rm
            .ssh_output(crate::infra::podman::CommandOutput {
                code: Some(0),
                ..Default::default()
            }); // daemon-reload

        let removed = remove_orphan_project_units(&podman, &pool, &reference_dir)
            .await
            .unwrap();
        // Something was removed: the caller must supersede any in-flight
        // startup snapshot, which still holds the deleted project resolved
        // (review of PR #63).
        assert!(removed);

        use crate::infra::podman::fake::PodmanCall;
        assert_eq!(
            podman.calls(),
            vec![
                PodmanCall::ssh(&[
                    "systemctl",
                    "--user",
                    "stop",
                    "fadogen-ghost-php.service",
                    "fadogen-ghost-aaaa1111-mariadb11-data-volume.service",
                    "fadogen-ghost-pod.service",
                ]),
                PodmanCall::ssh(&[
                    "rm",
                    "-f",
                    &format!("{}/'fadogen-ghost.pod'", super::super::units::QUADLET_DIR),
                    &format!(
                        "{}/'fadogen-ghost-aaaa1111-mariadb11-data.volume'",
                        super::super::units::QUADLET_DIR
                    ),
                    &format!(
                        "{}/'fadogen-ghost-php.container'",
                        super::super::units::QUADLET_DIR
                    ),
                ]),
                PodmanCall::ssh(&["systemctl", "--user", "daemon-reload"]),
            ]
        );
        for name in [
            "fadogen-ghost.pod",
            "fadogen-ghost-php.container",
            "fadogen-ghost-aaaa1111-mariadb11-data.volume",
            "fadogen-ghost.applied",
        ] {
            assert!(!reference_dir.join(name).exists(), "{name} must be gone");
        }
    }

    #[tokio::test]
    async fn orphan_removal_spares_a_living_project_even_with_a_missing_tree() {
        // A project whose tree is missing is skipped by the resolution but
        // NOT deleted: its Units and their desired state must survive the
        // reconciliation. Living slugs come from the whole database, not
        // from the resolved pods.
        let (_dir, pool, reference_dir) = setup().await;
        let ghost = create_project(&pool, "treeless", "8.4", None).await;
        std::fs::remove_dir_all(&ghost.path).unwrap();
        std::fs::write(
            reference_dir.join("fadogen-treeless.pod"),
            format!(
                "# FadogenProject={}\n[Pod]\n\n[Install]\nWantedBy=default.target\n",
                volume_key(&ghost.id).unwrap()
            ),
        )
        .unwrap();
        let podman = crate::infra::podman::fake::ScriptedPodman::new();

        let removed = remove_orphan_project_units(&podman, &pool, &reference_dir)
            .await
            .unwrap();

        // Nothing orphan: no remote call at all, the copy stays, and the
        // caller has no startup snapshot to supersede.
        assert!(!removed);
        assert!(podman.calls().is_empty());
        assert!(reference_dir.join("fadogen-treeless.pod").is_file());
    }

    /// Writes `content` as the `.env` of the test project named `name`.
    fn write_env(name: &str, content: &str) {
        let path = std::path::Path::new(&existing_project_path(name)).join(".env");
        std::fs::write(path, content).unwrap();
    }

    /// Registers an installed native service: the row a project's `.env`
    /// resolves its own instance against, by engine and port.
    async fn register_native_service(
        pool: &SqlitePool,
        service_type: ServiceType,
        major: &str,
        port: u16,
    ) {
        crate::domain::services::datastore::repository::register_service(
            pool,
            &crate::domain::services::datastore::model::ServiceVersion::new(
                service_type,
                major,
                "0.0.0",
                "test-archive",
                port,
            ),
        )
        .await
        .expect("register native cache");
    }

    #[tokio::test]
    async fn stateful_services_derive_from_the_project_env() {
        // The Project model stores no service list: the .env is the source
        // of truth the app itself reads (issue #48), so the pod members
        // derive from the same keys.
        let (_dir, pool, reference_dir) = setup().await;
        php_repo::set_default_php_version(&pool, "8.4")
            .await
            .unwrap();
        let created = create_project(&pool, "envful", "8.4", None).await;
        write_env(
            "envful",
            "DB_CONNECTION=mariadb\nDB_PORT=3307\nDB_DATABASE=envful\nDB_USERNAME=root\nDB_PASSWORD=\nCACHE_STORE=redis\nREDIS_PORT=6379\n",
        );

        let pods = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
            .await
            .unwrap()
            .pods;

        let pod = &pods[0];
        let database = pod.database.as_ref().expect("database derived");
        assert_eq!(database.engine, DatabaseEngine::MariaDb);
        assert_eq!(database.port, 3307);
        assert_eq!(database.database, "envful");
        // No native Valkey installed: the redis-protocol cache is Redis.
        let cache = pod.cache.as_ref().expect("cache derived");
        assert_eq!(cache.engine, CacheEngine::Redis);
        assert_eq!(cache.port, 6379);
        // The stateful members and their named volumes reach the Units, the
        // volumes keyed by the project's persistent identity (its database
        // id, so a later project reusing the slug never mounts them) and by
        // the major: with no native instance installed, the project takes
        // the highest major the catalog pins (ADR 0025).
        let key: String = created
            .id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .take(8)
            .collect();
        let names: Vec<String> = pod.units().iter().map(Quadlet::file_name).collect();
        assert_eq!(
            names,
            [
                "fadogen-envful.pod".to_string(),
                "fadogen-envful-php.container".to_string(),
                format!("fadogen-envful-{key}-mariadb12-data.volume"),
                "fadogen-envful-db.container".to_string(),
                format!("fadogen-envful-{key}-redis8-data.volume"),
                "fadogen-envful-cache.container".to_string(),
            ]
        );
    }

    #[tokio::test]
    async fn a_project_without_env_gets_no_stateful_member() {
        let (_dir, pool, reference_dir) = setup().await;
        php_repo::set_default_php_version(&pool, "8.4")
            .await
            .unwrap();
        create_project(&pool, "envless", "8.4", None).await;
        let env = std::path::Path::new(&existing_project_path("envless")).join(".env");
        // The shared test tree persists across runs: make sure no previous
        // test left a .env behind.
        let _ = std::fs::remove_file(&env);

        let pods = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
            .await
            .unwrap()
            .pods;

        assert_eq!(pods[0].database, None);
        assert_eq!(pods[0].cache, None);
    }

    #[tokio::test]
    async fn an_unreadable_env_refuses_its_project_alone() {
        // Silently dropping the database member because the .env cannot be
        // read would deposit a pod whose app has no database: only NotFound
        // means "no services".
        let (_dir, pool, reference_dir) = setup().await;
        php_repo::set_default_php_version(&pool, "8.4")
            .await
            .unwrap();
        create_project(&pool, "envbroken", "8.4", None).await;
        let env = std::path::Path::new(&existing_project_path("envbroken")).join(".env");
        let _ = std::fs::remove_file(&env);
        let _ = std::fs::remove_dir_all(&env);
        // A directory under the .env name: readable as a path, not a file.
        std::fs::create_dir(&env).unwrap();

        let resolved = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
            .await
            .expect("the loop survives one project's refusal");
        std::fs::remove_dir_all(&env).unwrap();

        assert!(resolved.pods.is_empty());
        let (_, failure) = resolved.refused.first().expect("refusal recorded");
        assert!(matches!(failure, ServiceError::InitFailed(d) if d.contains(".env")));
    }

    /// Registers an installed native Reverb, so the proxied `.env` address
    /// has a native port to resolve to.
    async fn register_reverb(pool: &SqlitePool, port: u16) {
        crate::domain::services::reverb::repository::register(
            pool,
            &crate::domain::services::reverb::model::ReverbConfig {
                version: "1.10.2".into(),
                archive_sha256: "a".repeat(64),
                port,
                auto_start: true,
                installed_at: crate::infra::now_rfc3339(),
            },
        )
        .await
        .expect("register native Reverb");
    }

    #[tokio::test]
    async fn the_proxied_reverb_resolves_to_the_native_port_in_plain_http() {
        // The generation writes the Proxy local's name, which a pod neither
        // resolves nor trusts a certificate from: the member joins the
        // native server itself, so the resolution reads the port that
        // server actually listens on.
        let (_dir, pool, reference_dir) = setup().await;
        php_repo::set_default_php_version(&pool, "8.4")
            .await
            .unwrap();
        create_project(&pool, "broadcaster", "8.4", None).await;
        write_env(
            "broadcaster",
            "REVERB_HOST=reverb.dev.localhost\nREVERB_PORT=443\nREVERB_SCHEME=https\n",
        );
        register_reverb(&pool, 8081).await;

        let pods = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
            .await
            .unwrap()
            .pods;
        assert_eq!(
            pods[0].reverb,
            Some(SharedReverb {
                port: 8081,
                scheme: "http".into(),
            })
        );
    }

    #[tokio::test]
    async fn the_shared_native_services_of_an_env_travel_into_the_pod() {
        // Typesense and Garage keep the port their `.env` carries, the
        // generation wrote the native one, so the resolution only has to
        // carry what the derivation found.
        let (_dir, pool, reference_dir) = setup().await;
        php_repo::set_default_php_version(&pool, "8.4")
            .await
            .unwrap();
        create_project(&pool, "shared", "8.4", None).await;
        write_env(
            "shared",
            "SCOUT_DRIVER=typesense\nTYPESENSE_HOST=127.0.0.1\nTYPESENSE_PORT=8108\n\
             AWS_ENDPOINT=http://127.0.0.1:3900\n",
        );

        let pods = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
            .await
            .unwrap()
            .pods;
        assert!(pods[0].typesense);
        assert_eq!(
            pods[0].s3_endpoint,
            Some(SharedEndpoint {
                scheme: "http".into(),
                port: Some(3900),
                path: String::new(),
            })
        );
    }

    /// What the metadata of a platform with no native Typesense nor Garage
    /// answer, Windows today (ADR 0025).
    fn no_shared_build() -> NativeBuilds {
        NativeBuilds {
            typesense: false,
            garage: false,
            ..NativeBuilds::all_served()
        }
    }

    const SHARED_ENV: &str = "SCOUT_DRIVER=typesense\nTYPESENSE_HOST=127.0.0.1\n\
                              TYPESENSE_API_KEY=fadogen-typesense-key\n\
                              AWS_ACCESS_KEY_ID=GK6661646f67656e3067617261\n\
                              TYPESENSE_PORT=8109\nAWS_ENDPOINT=http://127.0.0.1:3900\n\
                              AWS_BUCKET=shared\n";

    #[tokio::test]
    async fn a_platform_without_the_native_builds_gives_the_pod_both_members() {
        let (_dir, pool, reference_dir) = setup().await;
        php_repo::set_default_php_version(&pool, "8.4")
            .await
            .unwrap();
        let project = create_project(&pool, "sharedmembers", "8.4", None).await;
        write_env("sharedmembers", SHARED_ENV);

        let php_root = php_root(&reference_dir);
        let resolve = |builds| {
            resolve_project_pod(
                &pool,
                &php_root,
                &reference_dir,
                &project.id,
                true,
                None,
                builds,
            )
        };
        let pod = resolve(no_shared_build()).await.unwrap();
        assert_eq!(
            pod.typesense_member,
            Some(ProjectTypesense {
                image: catalog::typesense_image(),
                port: 8109,
            })
        );
        assert_eq!(
            pod.garage_member,
            Some(ProjectGarage {
                image: catalog::garage_image(),
                bucket: Some("shared".into()),
            })
        );
        assert_eq!(
            pod.garage_start_timeout(),
            std::time::Duration::from_secs(90)
        );

        // The same project where both builds are served: no member, and the
        // pod the gateway tests already describe.
        let pod = resolve(NativeBuilds::all_served()).await.unwrap();
        assert_eq!(pod.typesense_member, None);
        assert_eq!(pod.garage_member, None);
        assert!(pod.garage_start_timeout().is_zero());
        assert_eq!(pod.units().len(), 2);
    }

    #[tokio::test]
    async fn a_shared_member_on_a_port_the_pod_already_binds_refuses_its_project() {
        // Every member shares the pod's network namespace. A Typesense on
        // 8080 is fine natively and takes FrankenPHP's port as a member:
        // one of the two would never start, and every pass would fail the
        // same way. The project is refused alone, with the port named.
        let (_dir, pool, reference_dir) = setup().await;
        php_repo::set_default_php_version(&pool, "8.4")
            .await
            .unwrap();
        let project = create_project(&pool, "clashing", "8.4", None).await;
        let php_root = php_root(&reference_dir);
        let resolve = |builds| {
            resolve_project_pod(
                &pool,
                &php_root,
                &reference_dir,
                &project.id,
                true,
                None,
                builds,
            )
        };
        for (env, port) in [
            ("TYPESENSE_PORT=8080\n", "8080"),
            // Garage's own S3 port inside the pod.
            (
                "TYPESENSE_PORT=3900\nAWS_ENDPOINT=http://127.0.0.1:3900\n\
                 AWS_ACCESS_KEY_ID=GK6661646f67656e3067617261\n",
                "3900",
            ),
            ("TYPESENSE_PORT=6379\nSESSION_DRIVER=redis\n", "6379"),
            // Its own peering port: one member, two listeners.
            ("TYPESENSE_PORT=8107\n", "8107"),
        ] {
            write_env(
                "clashing",
                &format!(
                    "SCOUT_DRIVER=typesense\nTYPESENSE_HOST=127.0.0.1\n\
                     TYPESENSE_API_KEY=fadogen-typesense-key\n{env}"
                ),
            );
            let failure = resolve(no_shared_build()).await.unwrap_err().to_string();
            assert!(failure.contains(port), "{failure}");
            // The same `.env` where Typesense is native binds nothing in
            // the pod: nothing to refuse, as before.
            resolve(NativeBuilds::all_served()).await.unwrap();
        }
    }

    #[tokio::test]
    async fn a_database_on_the_frankenphp_port_refuses_its_project() {
        // Once the database is a member, a `DB_PORT=8080` takes
        // FrankenPHP's port, in a pod that carries no shared member: the
        // project is refused, the clash named.
        let (_dir, pool, reference_dir) = setup().await;
        php_repo::set_default_php_version(&pool, "8.4")
            .await
            .unwrap();
        let project = create_project(&pool, "frankenport", "8.4", None).await;
        write_env("frankenport", "DB_CONNECTION=mariadb\nDB_PORT=8080\n");

        let failure = resolve_project_pod(
            &pool,
            &php_root(&reference_dir),
            &reference_dir,
            &project.id,
            true,
            None,
            NativeBuilds::all_served(),
        )
        .await
        .expect_err("the database takes FrankenPHP's port");

        assert!(
            matches!(
                &failure,
                ServiceError::InvalidInput(detail)
                    if ["frankenport", "database", "PHP", "8080"]
                        .iter()
                        .all(|named| detail.contains(named))
            ),
            "{failure:?}"
        );
    }

    #[tokio::test]
    async fn a_database_and_a_cache_on_one_port_refuse_their_project() {
        // Two members of one pod cannot listen on one port: the second
        // would never start, at every pass.
        let (_dir, pool, reference_dir) = setup().await;
        php_repo::set_default_php_version(&pool, "8.4")
            .await
            .unwrap();
        let project = create_project(&pool, "twinports", "8.4", None).await;
        write_env(
            "twinports",
            "DB_CONNECTION=pgsql\nDB_PORT=6380\nCACHE_STORE=redis\nREDIS_PORT=6380\n",
        );

        let failure = resolve_project_pod(
            &pool,
            &php_root(&reference_dir),
            &reference_dir,
            &project.id,
            true,
            None,
            NativeBuilds::all_served(),
        )
        .await
        .expect_err("the cache takes the database's port");

        assert!(
            matches!(
                &failure,
                ServiceError::InvalidInput(detail)
                    if ["twinports", "cache", "database", "6380"]
                        .iter()
                        .all(|named| detail.contains(named))
            ),
            "{failure:?}"
        );
    }

    #[tokio::test]
    async fn a_port_clash_in_one_pod_refuses_its_project_alone() {
        // Every pass over all the pods reads the bulk resolution: a clash
        // in one `.env` is recorded under its project, and every other pod
        // still resolves (ADR 0025).
        let (_dir, pool, reference_dir) = setup().await;
        php_repo::set_default_php_version(&pool, "8.4")
            .await
            .unwrap();
        let clashing = create_project(&pool, "portclash", "8.4", None).await;
        write_env("portclash", "DB_CONNECTION=mariadb\nDB_PORT=8080\n");
        create_project(&pool, "portsound", "8.4", None).await;
        write_env("portsound", "DB_CONNECTION=mariadb\nDB_PORT=3306\n");

        let resolved = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
            .await
            .expect("the loop survives one project's refusal");

        assert_eq!(
            resolved
                .pods
                .iter()
                .map(|pod| pod.slug.as_str())
                .collect::<Vec<_>>(),
            ["portsound"],
            "every other pod still resolves"
        );
        let (refused_id, failure) = resolved
            .refused
            .first()
            .expect("the refusal is recorded under its project");
        assert_eq!(refused_id, &clashing.id);
        assert!(
            matches!(failure, ServiceError::InvalidInput(detail) if detail.contains("8080")),
            "{failure:?}"
        );
    }

    #[tokio::test]
    async fn a_local_server_the_developer_runs_never_becomes_a_member() {
        // Any loopback endpoint derives as a shared service, a MinIO or a
        // Typesense the developer runs included. Under Fadogen's member the
        // first would lose its endpoint and the second its key: only the
        // `.env` that carries Fadogen's own credentials names a service a
        // pod may carry (ADR 0025).
        let (_dir, pool, reference_dir) = setup().await;
        php_repo::set_default_php_version(&pool, "8.4")
            .await
            .unwrap();
        let project = create_project(&pool, "ownservers", "8.4", None).await;
        write_env(
            "ownservers",
            "SCOUT_DRIVER=typesense\nTYPESENSE_HOST=127.0.0.1\nTYPESENSE_API_KEY=mine\n\
             AWS_ENDPOINT=http://127.0.0.1:9000\nAWS_ACCESS_KEY_ID=minioadmin\n",
        );

        let pod = resolve_project_pod(
            &pool,
            &php_root(&reference_dir),
            &reference_dir,
            &project.id,
            true,
            None,
            no_shared_build(),
        )
        .await
        .unwrap();
        assert_eq!(pod.typesense_member, None);
        assert_eq!(pod.garage_member, None);
        // Still joined on the gateway, as before.
        assert!(pod.typesense);
        assert!(pod.s3_endpoint.is_some());
        let asked = undeposited_shared_use(&pool, &reference_dir, &project.id)
            .await
            .unwrap();
        assert!(!asked.any(), "nothing to ask the platform about");
    }

    #[tokio::test]
    async fn a_deposited_shared_member_outlives_an_unanswered_probe() {
        // The fact comes from a network probe that answers "served" when it
        // gets no answer, and the launch pass never even asks: a member
        // already deposited decides, like the cache's (ADR 0025). A Windows
        // host gone offline keeps the Typesense and the Garage it runs.
        let (_dir, pool, reference_dir) = setup().await;
        php_repo::set_default_php_version(&pool, "8.4")
            .await
            .unwrap();
        let project = create_project(&pool, "keepsmembers", "8.4", None).await;
        write_env("keepsmembers", SHARED_ENV);
        let slug = slug_from_local_url(&project).expect("slug");
        let key = volume_key(&project.id).expect("key");
        for (file_name, volume) in [
            (catalog::project_typesense_file_name(&slug), "typesense"),
            (catalog::project_garage_file_name(&slug), "garage"),
        ] {
            std::fs::write(
                reference_dir.join(file_name),
                member_copy(&slug, &key, volume),
            )
            .unwrap();
        }

        let pods = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
            .await
            .unwrap()
            .pods;
        assert!(pods[0].typesense_member.is_some());
        assert!(pods[0].garage_member.is_some());

        // A `.env` that stops using the services drops the members, whose
        // files the stale-member removal then finds.
        write_env("keepsmembers", "APP_NAME=keepsmembers\n");
        let pods = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
            .await
            .unwrap()
            .pods;
        assert_eq!(pods[0].typesense_member, None);
        assert_eq!(pods[0].garage_member, None);
        let stale: Vec<String> = stale_member_units(&pods, &reference_dir)
            .iter()
            .map(Quadlet::file_name)
            .collect();
        assert_eq!(
            stale,
            [
                format!("fadogen-{slug}-typesense.container"),
                format!("fadogen-{slug}-garage.container"),
            ]
        );
    }

    #[tokio::test]
    async fn a_birth_replayed_by_the_launch_pass_keeps_the_members_it_was_owed() {
        // The creation planned on the pod carrying both services and the
        // birth gesture failed before any copy landed. The launch pass
        // replays that birth under "all served", never asking the network:
        // the token the birth wrote is what still says the pod carries the
        // members (ADR 0025).
        use crate::domain::services::mode::member_owed::{self, SharedMember};
        let (_dir, pool, reference_dir) = setup().await;
        php_repo::set_default_php_version(&pool, "8.4")
            .await
            .unwrap();
        let project = create_project(&pool, "owedmembers", "8.4", None).await;
        write_env("owedmembers", SHARED_ENV);
        let slug = slug_from_local_url(&project).expect("slug");
        let key = volume_key(&project.id).expect("key");
        let bulk = || async {
            resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
                .await
                .unwrap()
                .pods
        };

        // Without a token the replay would deposit a pod with no member.
        let pods = bulk().await;
        assert_eq!(pods[0].typesense_member, None);
        assert_eq!(pods[0].garage_member, None);

        for member in [SharedMember::Typesense, SharedMember::Garage] {
            member_owed::mark(&reference_dir, &slug, &key, member).unwrap();
        }
        let pods = bulk().await;
        assert!(pods[0].typesense_member.is_some());
        assert!(pods[0].garage_member.is_some());
        // An owed member is decided: a gesture asks nothing about it.
        let asked = undeposited_shared_use(&pool, &reference_dir, &project.id)
            .await
            .unwrap();
        assert!(!asked.any());

        // Once the copy is deposited it decides, and the token is consumed.
        std::fs::write(
            reference_dir.join(catalog::project_garage_file_name(&slug)),
            member_copy(&slug, &key, "garage"),
        )
        .unwrap();
        let pods = bulk().await;
        assert!(pods[0].garage_member.is_some());
        assert!(!member_owed::is_owed(&reference_dir, &slug, &key, SharedMember::Garage).unwrap());
        assert!(
            member_owed::is_owed(&reference_dir, &slug, &key, SharedMember::Typesense).unwrap()
        );

        // A `.env` that drops the service drops what it was owed with it.
        write_env("owedmembers", "APP_NAME=owedmembers\n");
        let pods = bulk().await;
        assert_eq!(pods[0].typesense_member, None);
        assert!(
            !member_owed::is_owed(&reference_dir, &slug, &key, SharedMember::Typesense).unwrap()
        );
    }

    #[tokio::test]
    async fn a_birth_marks_only_the_members_its_platform_cannot_serve_natively() {
        use crate::domain::services::mode::member_owed::{self, SharedMember};
        let (_dir, pool, reference_dir) = setup().await;
        let project = create_project(&pool, "marksowed", "8.4", None).await;
        write_env("marksowed", SHARED_ENV);
        let slug = slug_from_local_url(&project).expect("slug");
        let key = volume_key(&project.id).expect("key");
        let owed = |member| member_owed::is_owed(&reference_dir, &slug, &key, member).unwrap();

        // Where both builds are served nothing is owed, nor written.
        mark_owed_members(
            &pool,
            &reference_dir,
            &project.id,
            NativeBuilds::all_served(),
        )
        .await
        .unwrap();
        assert!(!owed(SharedMember::Typesense) && !owed(SharedMember::Garage));
        assert!(!reference_dir.join(".member-owed").exists());

        let no_garage = NativeBuilds {
            garage: false,
            ..NativeBuilds::all_served()
        };
        mark_owed_members(&pool, &reference_dir, &project.id, no_garage)
            .await
            .unwrap();
        assert!(owed(SharedMember::Garage));
        assert!(!owed(SharedMember::Typesense));
    }

    /// The reference copy of a shared member as the deposit writes it, which
    /// names the volume of the project it belongs to.
    fn member_copy(slug: &str, key: &str, volume: &str) -> String {
        format!("[Container]\nVolume=fadogen-{slug}-{key}-{volume}-data.volume:/data\n")
    }

    #[tokio::test]
    async fn a_member_copy_a_deleted_project_left_under_the_slug_decides_nothing() {
        // A later project reusing the slug finds the old project's member
        // copy, which the foreign-identity sweep is about to remove. Read
        // as this project's deposit it would consume the token, and a
        // deposit failing afterwards would leave the launch pass neither
        // the copy nor the token. The copy names the volume of the project
        // it belongs to: another identity decides nothing here.
        use crate::domain::services::mode::member_owed::{self, SharedMember};
        let (_dir, pool, reference_dir) = setup().await;
        let project = create_project(&pool, "reusedslug", "8.4", None).await;
        write_env("reusedslug", SHARED_ENV);
        let slug = slug_from_local_url(&project).expect("slug");
        let key = volume_key(&project.id).expect("key");
        std::fs::write(
            reference_dir.join(catalog::project_garage_file_name(&slug)),
            member_copy(&slug, "0ld1dent", "garage"),
        )
        .unwrap();
        member_owed::mark(&reference_dir, &slug, &key, SharedMember::Garage).unwrap();

        let asked = undeposited_shared_use(&pool, &reference_dir, &project.id)
            .await
            .unwrap();
        assert!(!asked.garage, "the token still decides");
        assert!(member_owed::is_owed(&reference_dir, &slug, &key, SharedMember::Garage).unwrap());

        // Without the token the foreign copy leaves the question open.
        member_owed::clear(&reference_dir, &slug, &key, SharedMember::Garage).unwrap();
        let asked = undeposited_shared_use(&pool, &reference_dir, &project.id)
            .await
            .unwrap();
        assert!(asked.garage);
    }

    #[tokio::test]
    async fn a_gesture_only_asks_about_the_services_it_has_no_member_for() {
        let (_dir, pool, reference_dir) = setup().await;
        let project = create_project(&pool, "asksbuilds", "8.4", None).await;
        write_env("asksbuilds", SHARED_ENV);
        let slug = slug_from_local_url(&project).expect("slug");

        let asked = undeposited_shared_use(&pool, &reference_dir, &project.id)
            .await
            .unwrap();
        assert_eq!(
            asked,
            SharedUse {
                typesense: true,
                garage: true,
            }
        );

        // A deposited member has already decided: nothing is asked of it.
        std::fs::write(
            reference_dir.join(catalog::project_typesense_file_name(&slug)),
            member_copy(&slug, &volume_key(&project.id).expect("key"), "typesense"),
        )
        .unwrap();
        let asked = undeposited_shared_use(&pool, &reference_dir, &project.id)
            .await
            .unwrap();
        assert_eq!(
            asked,
            SharedUse {
                typesense: false,
                garage: true,
            }
        );

        // A project that uses neither asks nothing at all.
        write_env("asksbuilds", "APP_NAME=asksbuilds\n");
        let asked = undeposited_shared_use(&pool, &reference_dir, &project.id)
            .await
            .unwrap();
        assert!(!asked.any());
    }

    #[tokio::test]
    async fn moving_the_native_reverb_port_changes_what_the_pod_runs_with() {
        // Only recreating a container propagates a pinned variable, so the
        // question a port move raises is whether the pods still run the
        // current rendering. Reverb's port is read from the installed
        // service, so moving it does change it, which is what
        // [`port_change_reaches_pods`] answers for the gesture.
        let (_dir, pool, reference_dir) = setup().await;
        php_repo::set_default_php_version(&pool, "8.4")
            .await
            .unwrap();
        create_project(&pool, "mover", "8.4", None).await;
        write_env("mover", "REVERB_HOST=reverb.dev.localhost\n");
        register_reverb(&pool, 8080).await;

        let resolve = async || {
            resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
                .await
                .unwrap()
                .pods
        };
        let before = resolve().await;
        crate::domain::services::reverb::repository::update_config(&pool, 8081, true)
            .await
            .unwrap();
        let after = resolve().await;

        assert_ne!(before[0].reverb, after[0].reverb);
        let follows = pods_following(ServiceId::Reverb).expect("pods follow Reverb");
        assert!(follows(&after[0]));
        // Typesense and Garage keep the port their project's `.env`
        // carries, so nothing a pod runs with follows their service row.
        assert!(pods_following(ServiceId::Typesense).is_none());
        assert!(pods_following(ServiceId::Garage).is_none());
    }

    #[tokio::test]
    async fn a_proxied_reverb_without_an_installed_server_pins_nothing() {
        // No installed Reverb, no port to join it on: the `.env` is left
        // alone rather than pinned to a guess.
        let (_dir, pool, reference_dir) = setup().await;
        php_repo::set_default_php_version(&pool, "8.4")
            .await
            .unwrap();
        create_project(&pool, "silent", "8.4", None).await;
        write_env("silent", "REVERB_HOST=reverb.dev.localhost\n");

        let pods = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
            .await
            .unwrap()
            .pods;
        assert_eq!(pods[0].reverb, None);
    }

    #[tokio::test]
    async fn the_cache_member_follows_the_native_instance_that_listens_on_its_own_port() {
        // The .env only ever says `redis` and a port. The project's native
        // instance is the installed cache that listens on THAT port, and its
        // flavour and its major become the member's (ADR 0025), another
        // instance on another port belongs to another project.
        let (_dir, pool, reference_dir) = setup().await;
        php_repo::set_default_php_version(&pool, "8.4")
            .await
            .unwrap();
        create_project(&pool, "cachey", "8.4", None).await;
        write_env("cachey", "SESSION_DRIVER=redis\n");
        register_native_service(&pool, ServiceType::Valkey, "9", 6379).await;

        let pods = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
            .await
            .unwrap()
            .pods;
        let cache = pods[0].cache.as_ref().expect("cache derived");
        assert_eq!(cache.engine, CacheEngine::Valkey);
        assert_eq!(cache.image.repository, "docker.io/valkey/valkey");

        // Redis installed alongside, on another port: it is not this
        // project's instance, and the member stays Valkey.
        register_native_service(&pool, ServiceType::Redis, "8", 6380).await;
        let pods = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
            .await
            .unwrap()
            .pods;
        assert_eq!(
            pods[0].cache.as_ref().expect("cache derived").engine,
            CacheEngine::Valkey
        );
    }

    #[tokio::test]
    async fn a_deposited_cache_member_keeps_its_engine_against_a_native_instance() {
        // Second rank of the order, right behind the birth gesture: the
        // engine is the one read back from the member already deposited,
        // the reference copy IS the state (ADR 0017), and a native
        // instance of the other flavour that starts listening on the
        // project's own port does not take it back (ADR 0025).
        let (_dir, pool, reference_dir) = setup().await;
        php_repo::set_default_php_version(&pool, "8.4")
            .await
            .unwrap();
        let project = create_project(&pool, "borncachey", "8.4", None).await;
        write_env("borncachey", "SESSION_DRIVER=redis\n");
        let slug = slug_from_local_url(&project).expect("slug");

        // Born with Valkey: the birth gesture settles the engine.
        let pod = resolve_project_pod(
            &pool,
            &php_root(&reference_dir),
            &reference_dir,
            &project.id,
            true,
            Some(CacheEngine::Valkey),
            NativeBuilds::all_served(),
        )
        .await
        .unwrap();
        let (_, member) = catalog::project_cache(&pod.spec()).expect("cache member");
        std::fs::write(
            reference_dir.join(catalog::project_cache_file_name(&slug)),
            member.render(),
        )
        .unwrap();

        // A native Redis is installed later on the port the `.env` names,
        // which is what the reconciliation at every app launch resolves
        // against. Every later resolution still reads the engine and the
        // major back off that copy: the member holds the keys, and its
        // volume is keyed by both.
        register_native_service(&pool, ServiceType::Redis, "8", 6379).await;
        let pod = resolve_project_pod(
            &pool,
            &php_root(&reference_dir),
            &reference_dir,
            &project.id,
            true,
            None,
            NativeBuilds::all_served(),
        )
        .await
        .unwrap();
        let cache = pod.cache.as_ref().expect("cache derived");
        assert_eq!(cache.engine, CacheEngine::Valkey);
        assert_eq!(cache.image.repository, "docker.io/valkey/valkey");
    }

    #[tokio::test]
    async fn a_deposited_database_member_keeps_its_major_against_a_native_instance() {
        // The member holds the rows and its volume is keyed by its major,
        // so a native instance of another major installed later for another
        // project does not pull it down at the next launch (ADR 0025). The
        // resolution reads the same answer the switch-back plan does.
        let (_dir, pool, reference_dir) = setup().await;
        php_repo::set_default_php_version(&pool, "8.4")
            .await
            .unwrap();
        let project = create_project(&pool, "rowful", "8.4", None).await;
        write_env("rowful", "DB_CONNECTION=mariadb\nDB_PORT=3306\n");
        let slug = slug_from_local_url(&project).expect("slug");
        std::fs::write(
            reference_dir.join(catalog::project_database_file_name(&slug)),
            "Image=docker.io/library/mariadb:12.3.3\n",
        )
        .unwrap();
        register_native_service(&pool, ServiceType::MariaDB, "11", 3306).await;

        let pods = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
            .await
            .unwrap()
            .pods;
        let database = pods[0].database.as_ref().expect("database derived");
        assert_eq!(catalog::image_major(&database.image.tag), "12");
        let (volume, _) = catalog::project_database(&pods[0].spec()).expect("database member");
        assert_eq!(
            volume.file_name(),
            format!(
                "fadogen-rowful-{}-mariadb12-data.volume",
                pods[0].volume_key
            )
        );
    }

    #[tokio::test]
    async fn a_deposited_cache_major_the_catalog_dropped_refuses_its_project_alone() {
        // The member's major outranks the native instance, so a major the
        // catalog has stopped pinning an image for refuses this project
        // instead of silently moving its keys onto the instance's volume
        // (ADR 0025). Its way out is the switch back native, which copies.
        let (_dir, pool, reference_dir) = setup().await;
        php_repo::set_default_php_version(&pool, "8.4")
            .await
            .unwrap();
        let refused = create_project(&pool, "stale", "8.4", None).await;
        write_env("stale", "SESSION_DRIVER=redis\n");
        let slug = slug_from_local_url(&refused).expect("slug");
        std::fs::write(
            reference_dir.join(catalog::project_cache_file_name(&slug)),
            "Image=docker.io/library/redis:7.4.1\n",
        )
        .unwrap();
        // The instance that used to decide, and would have taken the member
        // to its own major without a word.
        register_native_service(&pool, ServiceType::Redis, "8", 6379).await;
        create_project(&pool, "fine", "8.4", None).await;
        write_env("fine", "SESSION_DRIVER=redis\n");

        let resolved = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
            .await
            .unwrap();
        assert_eq!(resolved.pods.len(), 1);
        assert_eq!(resolved.pods[0].slug, "fine");
        assert_eq!(resolved.refused.len(), 1);
        assert_eq!(resolved.refused[0].0, refused.id);
        assert!(matches!(
            resolved.refused[0].1,
            ServiceError::NoDatastoreImage { ref service, ref version, .. }
                if service == "Redis" && version == "7"
        ));
    }

    #[tokio::test]
    async fn a_deposited_database_major_the_catalog_dropped_refuses_its_project_alone() {
        // Same refusal as the cache's, for the same reason: a member whose
        // major the catalog pins no image for is refused alone instead of
        // being moved onto the native instance's major, which would leave
        // its rows in the volume the old major keyed (ADR 0025). Its way
        // out is the switch back native, which copies them.
        let (_dir, pool, reference_dir) = setup().await;
        php_repo::set_default_php_version(&pool, "8.4")
            .await
            .unwrap();
        let refused = create_project(&pool, "dropped", "8.4", None).await;
        write_env("dropped", "DB_CONNECTION=mariadb\nDB_PORT=3306\n");
        let slug = slug_from_local_url(&refused).expect("slug");
        std::fs::write(
            reference_dir.join(catalog::project_database_file_name(&slug)),
            "Image=docker.io/library/mariadb:9.7.1\n",
        )
        .unwrap();
        register_native_service(&pool, ServiceType::MariaDB, "11", 3306).await;
        create_project(&pool, "sound", "8.4", None).await;
        write_env("sound", "DB_CONNECTION=mariadb\nDB_PORT=3306\n");

        let resolved = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
            .await
            .unwrap();
        assert_eq!(resolved.pods.len(), 1);
        assert_eq!(resolved.pods[0].slug, "sound");
        assert_eq!(resolved.refused.len(), 1);
        assert_eq!(resolved.refused[0].0, refused.id);
        assert!(matches!(
            resolved.refused[0].1,
            ServiceError::NoDatastoreImage { ref service, ref version, .. }
                if service == "MariaDB" && version == "9"
        ));
    }

    #[tokio::test]
    async fn a_major_the_catalog_pins_no_image_for_refuses_its_project_alone() {
        // A native major Fadogen serves but pins no image for cannot run in
        // Container mode. The refusal is per project, exactly like a PHP
        // version without FrankenPHP image (ADR 0025): every other pod still
        // resolves.
        let (_dir, pool, reference_dir) = setup().await;
        php_repo::set_default_php_version(&pool, "8.4")
            .await
            .unwrap();
        let refused = create_project(&pool, "unpinned", "8.4", None).await;
        write_env("unpinned", "DB_CONNECTION=pgsql\nDB_PORT=5499\n");
        register_native_service(&pool, ServiceType::PostgreSQL, "13", 5499).await;
        create_project(&pool, "fine", "8.4", None).await;
        write_env("fine", "DB_CONNECTION=pgsql\nDB_DATABASE=fine\n");

        let resolved = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
            .await
            .unwrap();
        assert_eq!(resolved.pods.len(), 1);
        assert_eq!(resolved.pods[0].slug, "fine");
        assert_eq!(resolved.refused.len(), 1);
        assert_eq!(resolved.refused[0].0, refused.id);
        assert!(matches!(
            resolved.refused[0].1,
            ServiceError::NoDatastoreImage { ref service, ref version, .. }
                if service == "PostgreSQL" && version == "13"
        ));
    }

    #[tokio::test]
    async fn the_database_member_carries_the_major_of_its_native_instance() {
        // End to end: the `.env` names an engine and a port, the installed
        // services name the major, and the member's image, volume and data
        // mount all follow it (ADR 0025).
        let (_dir, pool, reference_dir) = setup().await;
        php_repo::set_default_php_version(&pool, "8.4")
            .await
            .unwrap();
        create_project(&pool, "majorful", "8.4", None).await;
        write_env(
            "majorful",
            "DB_CONNECTION=pgsql\nDB_PORT=5433\nDB_DATABASE=majorful\n",
        );
        register_native_service(&pool, ServiceType::PostgreSQL, "18", 5433).await;

        let pods = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
            .await
            .unwrap()
            .pods;
        let database = pods[0].database.as_ref().expect("database derived");
        assert_eq!(catalog::image_major(&database.image.tag), "18");
        let (volume, container) =
            catalog::project_database(&pods[0].spec()).expect("database member");
        assert_eq!(
            volume.file_name(),
            format!(
                "fadogen-majorful-{}-postgresql18-data.volume",
                pods[0].volume_key
            )
        );
        // The 18 image moved its volume up from /var/lib/postgresql/data.
        assert!(
            container.render().contains(":/var/lib/postgresql\n"),
            "{}",
            container.render()
        );
    }

    /// A resolved pod for the pure reference-comparison tests, no database
    /// involved.
    fn plain_pod(slug: &str) -> ProjectPod {
        ProjectPod {
            project_id: format!("{slug}-id"),
            replayed_off: false,
            slug: slug.into(),
            path: test_tree(&format!("/tmp/{slug}")),
            webroot: test_tree(&format!("/tmp/{slug}/public")),
            runtime: Default::default(),
            php_version: "8.4".into(),
            php_config: PhpConfig::default(),
            image: catalog::frankenphp_image("8.4").expect("PHP 8.4 image"),
            container_port: 20001,
            enabled: true,
            octane: false,
            volume_key: "aaaa1111".into(),
            database: None,
            schema_connection: None,
            cache: None,
            typesense: false,
            typesense_member: None,
            s3_endpoint: None,
            garage_member: None,
            reverb: None,
        }
    }

    #[test]
    fn the_platform_decides_the_user_of_the_php_member() {
        // The member takes its user from the source the write probe reads,
        // keyed by the channel of the platform: root of the container on a
        // rootless Linux host, the image default in the Machine (ADR 0014).
        let pod = plain_pod("alpha");
        let linux = Platform {
            os: "linux",
            arch: "x86_64",
        };
        for platform in [linux, Platform::MACOS_ARM64] {
            let member = catalog::project_php(&pod.spec_on(platform)).expect("PHP 8.4 image");
            assert_eq!(
                member.user,
                php_member_user(platform.podman_channel()),
                "{platform:?}"
            );
        }
        let render = |platform| {
            catalog::project_php(&pod.spec_on(platform))
                .expect("PHP 8.4 image")
                .render()
        };
        assert!(render(linux).contains("\nUser=0:0\n"));
        assert!(!render(Platform::MACOS_ARM64).contains("User="));
    }

    /// The `--volume` value of the write probe run on `platform` for `pod`,
    /// as `podman` receives it.
    async fn probe_volume_on(platform: Platform, pod: &ProjectPod) -> String {
        use crate::infra::podman::fake::ScriptedPodman;
        let podman = ScriptedPodman::on(platform.podman_channel())
            .ssh_output(crate::infra::podman::CommandOutput::default());
        // The host side of the round trip is not arranged: only the
        // recorded command matters here.
        let _ = super::super::probe::probe_project_write(&podman, platform, &pod.path, &pod.image)
            .await;
        let calls = podman.calls();
        let [call] = calls.as_slice() else {
            panic!("one probe command expected, got {calls:?}");
        };
        call.script_var("VOLUME")
            .expect("the probe mounts the project")
    }

    #[tokio::test]
    async fn the_platform_decides_the_name_of_the_project_mount() {
        // The member and the write probe mount the tree under the name the
        // platform gives it, read from one source, on both sides of the
        // volume: the host path where the path identity holds, the WSL
        // name in the Windows Machine, which Windows cannot tell from macOS
        // by its channel (ADR 0014).
        let windows = Platform {
            os: "windows",
            arch: "x86_64",
        };
        let linux = Platform {
            os: "linux",
            arch: "x86_64",
        };
        let windows_pod = ProjectPod {
            path: PathBuf::from(r"C:\Users\Zoé\My Projects\alpha"),
            webroot: PathBuf::from(r"C:\Users\Zoé\My Projects\alpha\public"),
            octane: true,
            ..plain_pod("alpha")
        };
        // Where the path identity holds, the name is the host path itself.
        let host = test_tree("/tmp/alpha");
        let host = host.to_str().expect("the fixture path is UTF-8");
        for (platform, pod, name) in [
            (windows, &windows_pod, "/mnt/c/Users/Zoé/My Projects/alpha"),
            (linux, &plain_pod("alpha"), host),
            (Platform::MACOS_ARM64, &plain_pod("alpha"), host),
        ] {
            assert_eq!(
                platform
                    .machine_path(&pod.path)
                    .expect("the tree has a name"),
                name,
                "{platform:?}"
            );
            let member = catalog::project_php(&pod.spec_on(platform)).expect("PHP 8.4 image");
            let mounts: Vec<_> = member
                .volumes
                .iter()
                .map(|mount| (mount.source.clone(), mount.target.clone()))
                .collect();
            assert_eq!(
                mounts,
                [(VolumeSource::HostPath(name.into()), name.to_string())],
                "{platform:?}"
            );
            let options = project_mount_relabel(platform.podman_channel())
                .map(|relabel| format!(":{relabel}"))
                .unwrap_or_default();
            assert_eq!(
                probe_volume_on(platform, pod).await,
                format!("{name}:{name}{options}"),
                "{platform:?}"
            );
        }
    }

    #[test]
    fn windows_hands_its_member_every_path_under_the_machine_name() {
        // Inside the container the tree lives at its mount target, so the
        // base directory, the webroot and the Octane command follow the
        // name of the mount and never the Windows path.
        let windows = Platform {
            os: "windows",
            arch: "x86_64",
        };
        let pod = ProjectPod {
            path: PathBuf::from(r"D:\a\alpha"),
            webroot: PathBuf::from(r"D:\a\alpha\public"),
            octane: true,
            ..plain_pod("alpha")
        };
        let rendered = catalog::project_php(&pod.spec_on(windows))
            .expect("PHP 8.4 image")
            .render();
        for line in [
            "\nVolume=/mnt/d/a/alpha:/mnt/d/a/alpha\n",
            "\nEnvironment=APP_BASE_DIR=/mnt/d/a/alpha\n",
            "/mnt/d/a/alpha/public",
            "/mnt/d/a/alpha/artisan octane:start",
        ] {
            assert!(rendered.contains(line), "{line}: {rendered}");
        }
        assert!(!rendered.contains("D:"), "{rendered}");
    }

    #[test]
    fn a_tree_the_platform_cannot_name_refuses_the_resolution_of_its_pod() {
        // A project on a network share has no name inside the Windows
        // Machine: its pod refuses to resolve, by the named error, before
        // any Unit is composed. The same tree resolves where the path
        // identity holds.
        let windows = Platform {
            os: "windows",
            arch: "x86_64",
        };
        let share = Path::new(r"\\server\share\alpha");
        let refused = named_tree(windows, share).expect_err("a share has no name");
        assert!(
            matches!(
                &refused,
                ServiceError::UntranslatablePath { path, .. } if path == r"\\server\share\alpha"
            ),
            "{refused:?}"
        );
        let (path, _) = named_tree(windows, Path::new(r"D:\a\alpha")).expect("a drive path");
        assert_eq!(path, Path::new(r"D:\a\alpha"));
        named_tree(Platform::MACOS_ARM64, share).expect("named as it is");
    }

    #[test]
    fn the_platform_decides_the_relabel_of_the_project_mount() {
        // The mount takes its relabel from the source the write probe
        // reads, keyed by the channel of the platform: shared on a Linux
        // host, where SELinux may guard the home directory, none through
        // the virtiofs mount of the Machine (ADR 0014).
        let pod = plain_pod("alpha");
        let linux = Platform {
            os: "linux",
            arch: "x86_64",
        };
        for platform in [linux, Platform::MACOS_ARM64] {
            let member = catalog::project_php(&pod.spec_on(platform)).expect("PHP 8.4 image");
            let relabels: Vec<_> = member.volumes.iter().map(|mount| mount.relabel).collect();
            assert_eq!(
                relabels,
                [project_mount_relabel(platform.podman_channel())],
                "{platform:?}"
            );
        }
    }

    #[test]
    fn the_platform_decides_the_network_of_the_pod_and_the_gateway_of_its_member() {
        // On a Linux host the pod maps the host loopback with pasta and its
        // member is handed the mapped address, in the Machine the pod joins
        // the shared network and its member the name gvproxy resolves
        // (ADR 0025).
        let pod = plain_pod("alpha");
        let linux = Platform {
            os: "linux",
            arch: "x86_64",
        };
        for (platform, network, gateway) in [
            (
                linux,
                "\nNetwork=pasta:--map-host-loopback,169.254.1.3\n",
                "169.254.1.3",
            ),
            (
                Platform::MACOS_ARM64,
                "\nNetwork=fadogen.network\n",
                "host.containers.internal",
            ),
        ] {
            let spec = pod.spec_on(platform);
            let rendered = catalog::project_pod(&spec).render();
            assert!(rendered.contains(network), "{platform:?}: {rendered}");
            assert_eq!(rendered.matches("Network=").count(), 1, "{platform:?}");
            assert!(
                rendered.contains("\nPublishPort=127.0.0.1:20001:8080\n"),
                "{platform:?}: {rendered}"
            );
            let member = catalog::project_php(&spec).expect("PHP 8.4 image");
            let value = |key: &str| {
                member
                    .environment
                    .iter()
                    .find(|env| env.key == key)
                    .map(|env| env.value.clone())
            };
            assert_eq!(value("MAIL_HOST").as_deref(), Some(gateway), "{platform:?}");
            assert_eq!(
                value("MAILER_DSN"),
                Some(format!("smtp://{gateway}:1025")),
                "{platform:?}"
            );
        }
    }

    #[test]
    fn windows_hands_its_member_the_gateway_address_on_the_shared_network() {
        // The gateway of the platform and what the member receives are one
        // value: under user-mode networking `192.168.127.254` reaches the
        // Windows loopback, and `host.containers.internal` leads nowhere.
        // The pod stays on the shared network of the Machine, with no pasta
        // mapping (ADR 0025).
        let windows = Platform {
            os: "windows",
            arch: "x86_64",
        };
        let gateway = windows.host_gateway().expect("Windows has a gateway");
        assert_eq!(gateway, "192.168.127.254");
        let endpoint = catalog::SharedEndpoint {
            scheme: "http".into(),
            port: Some(3900),
            path: String::new(),
        };
        let pod = ProjectPod {
            // A tree the Windows platform can name: the member refuses any
            // other at the resolution of its pod.
            path: PathBuf::from(r"D:\a\alpha"),
            webroot: PathBuf::from(r"D:\a\alpha\public"),
            typesense: true,
            typesense_member: None,
            s3_endpoint: Some(endpoint),
            garage_member: None,
            reverb: Some(catalog::SharedReverb {
                port: 8080,
                scheme: "http".into(),
            }),
            ..plain_pod("alpha")
        };
        let spec = pod.spec_on(windows);

        let rendered = catalog::project_pod(&spec).render();
        assert!(
            rendered.contains("\nNetwork=fadogen.network\n"),
            "{rendered}"
        );
        assert_eq!(rendered.matches("Network=").count(), 1);
        assert!(!rendered.contains("pasta"), "{rendered}");

        let member = catalog::project_php(&spec).expect("PHP 8.4 image");
        let value = |key: &str| {
            member
                .environment
                .iter()
                .find(|env| env.key == key)
                .map(|env| env.value.clone())
        };
        for key in ["MAIL_HOST", "TYPESENSE_HOST", "REVERB_HOST"] {
            assert_eq!(value(key).as_deref(), Some(gateway), "{key}");
        }
        assert_eq!(value("MAILER_DSN"), Some(format!("smtp://{gateway}:1025")));
        assert_eq!(
            value("AWS_ENDPOINT"),
            Some(format!("http://{gateway}:3900"))
        );
        assert!(!member.render().contains("host.containers.internal"));
    }

    #[test]
    fn the_applied_marker_can_be_probed_and_invalidated() {
        // A boot-time gesture that fails after the redeposit must not leave
        // a current marker behind: on the next launch the remote inventory
        // is complete again, and only a pending marker keeps the pod in the
        // reconciliation's sight (review of PR #63). Clearing an absent
        // marker is a no-op.
        let dir = tempfile::tempdir().unwrap();
        let reference_dir = dir.path();
        let pod = plain_pod("markers");

        assert!(!has_applied_marker(reference_dir, "markers").unwrap());
        clear_applied_marker(reference_dir, "markers").unwrap();

        mark_applied(reference_dir, &pod).unwrap();
        assert!(has_applied_marker(reference_dir, "markers").unwrap());

        clear_applied_marker(reference_dir, "markers").unwrap();
        assert!(!has_applied_marker(reference_dir, "markers").unwrap());
        assert_eq!(
            pods_needing_reconciliation(std::slice::from_ref(&pod), reference_dir).len(),
            1,
            "a cleared marker reads as pending again"
        );
    }

    #[test]
    fn the_machine_boot_token_can_be_marked_probed_and_cleared() {
        // The token records that the app booted (or waited on) the Machine
        // and the boot gestures owed to that boot may not have run: a kill
        // between the boot and the gestures, the whole image pre-pull,
        // would otherwise strand every enabled pod that missed its boot
        // behind a current applied marker (issue #67). Clearing an absent
        // token is a no-op; marking creates the reference dir if needed.
        let dir = tempfile::tempdir().unwrap();
        let reference_dir = dir.path().join("nested");

        assert!(!machine_boot_pending(&reference_dir).unwrap());
        clear_machine_boot_pending(&reference_dir).unwrap();

        mark_machine_boot_pending(&reference_dir).unwrap();
        assert!(machine_boot_pending(&reference_dir).unwrap());

        clear_machine_boot_pending(&reference_dir).unwrap();
        assert!(!machine_boot_pending(&reference_dir).unwrap());
    }

    #[test]
    fn reconciliation_follows_the_applied_marker() {
        // The applied marker records the configuration the pod was last
        // known to run (or to be stopped) with, separate from the
        // deposited reference copies, whose advancing only means the files
        // landed, not that the running containers reloaded them. A pod
        // without a marker, or whose marker records another configuration,
        // needs a restart; marking is what ends the retry loop.
        let dir = tempfile::tempdir().unwrap();
        let reference_dir = dir.path();
        let pod = plain_pod("recon");

        let needing = pods_needing_reconciliation(std::slice::from_ref(&pod), reference_dir);
        assert_eq!(needing.len(), 1, "no marker: reconciliation needed");

        mark_applied(reference_dir, &pod).unwrap();
        assert!(
            pods_needing_reconciliation(std::slice::from_ref(&pod), reference_dir).is_empty(),
            "marker up to date: nothing to reconcile"
        );

        // The configuration moves (a member added by the .env): the marker
        // records the old rendering, reconciliation is needed again.
        let mut grown = plain_pod("recon");
        grown.cache = Some(ProjectCache {
            engine: CacheEngine::Redis,
            image: catalog::cache_image(CacheEngine::Redis, "8").unwrap(),
            port: 6379,
            username: String::new(),
            password: String::new(),
            redis_database: None,
            options: Vec::new(),
            prefixes: CachePrefixes::Known(vec!["app-database-".into()]),
        });
        assert_eq!(
            pods_needing_reconciliation(std::slice::from_ref(&grown), reference_dir).len(),
            1
        );
    }

    #[test]
    fn a_stale_pod_gets_its_gesture_from_its_observed_state() {
        let pod = |enabled, replayed_off| ProjectPod {
            enabled,
            replayed_off,
            ..plain_pod("stale")
        };
        for (enabled, replayed_off, state, expected) in [
            (true, false, "active", Some(StaleGesture::Restart)),
            (true, false, "activating", Some(StaleGesture::Restart)),
            (true, false, "failed", Some(StaleGesture::Restart)),
            (true, false, "inactive", None),
            (false, false, "active", Some(StaleGesture::TryRestart)),
            (false, true, "active", Some(StaleGesture::Stop)),
            (false, false, "failed", None),
            (false, false, "inactive", None),
        ] {
            assert_eq!(
                stale_gesture(&pod(enabled, replayed_off), state),
                expected,
                "enabled {enabled}, replayed off {replayed_off}, {state}"
            );
        }
    }

    #[tokio::test]
    async fn a_marker_older_than_the_start_bound_recycles_only_a_running_pod() {
        use crate::infra::podman::fake::{PodmanCall, ScriptedPodman};
        // The marker a release without the start bound recorded: the same
        // rendering, less the pod's `[Service]` section and the members'
        // `TimeoutStartSec=` line. Nothing else differs.
        let previous_marker = |pod: &ProjectPod| {
            pod_configuration(pod)
                .replace("\n[Service]\nTimeoutStartSec=90\n", "")
                .replace("TimeoutStartSec=90\n", "")
        };
        let switched_off = || ProjectPod {
            enabled: false,
            ..plain_pod("bound")
        };
        for (pod, state, verb) in [
            // A running pod is recycled onto the redeposited files, once.
            (plain_pod("bound"), "active", Some("restart")),
            // A pod stopped by hand stays down and reads the new files at
            // its next start: the launch never starts a pod (ADR 0017).
            (plain_pod("bound"), "inactive", None),
            // A switched-off pod still running is recycled only if it still
            // runs at the moment of the gesture, never revived.
            (switched_off(), "active", Some("try-restart")),
            (switched_off(), "inactive", None),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let marker = previous_marker(&pod);
            assert_ne!(marker, pod_configuration(&pod));
            assert!(!marker.contains("TimeoutStartSec") && !marker.contains("\n\n\n"));
            std::fs::write(applied_marker_path(dir.path(), &pod.slug), marker).unwrap();
            assert_eq!(
                pods_needing_reconciliation(std::slice::from_ref(&pod), dir.path()).len(),
                1,
                "the start bound alone makes the marker stale"
            );

            let podman = ScriptedPodman::new().ssh_output(crate::infra::podman::CommandOutput {
                code: Some(0),
                ..Default::default()
            });
            if let Some(gesture) = stale_gesture(&pod, state) {
                gesture.drive(&podman, &pod).await.unwrap();
            }

            let expected: Vec<PodmanCall> = verb
                .map(|verb| PodmanCall::ssh(&["systemctl", "--user", verb, &pod.pod_service()]))
                .into_iter()
                .collect();
            assert_eq!(podman.calls(), expected, "{state}, enabled {}", pod.enabled);
        }
    }

    #[test]
    fn a_renamed_garage_bucket_reaches_reconciliation() {
        // The bucket renders in no Unit: the marker records it beside them,
        // or a `.env` naming another bucket would never have it created.
        let dir = tempfile::tempdir().unwrap();
        let mut pod = plain_pod("bucketed");
        pod.garage_member = Some(ProjectGarage {
            image: catalog::garage_image(),
            bucket: Some("first".into()),
        });
        mark_applied(dir.path(), &pod).unwrap();
        assert!(pods_needing_reconciliation(std::slice::from_ref(&pod), dir.path()).is_empty());

        pod.garage_member.as_mut().unwrap().bucket = Some("second".into());
        assert_eq!(
            pods_needing_reconciliation(std::slice::from_ref(&pod), dir.path()).len(),
            1
        );

        // A pod without the member records its Units and nothing else, so
        // no pod deposited before the members existed reads as stale.
        let plain = plain_pod("plain");
        assert_eq!(
            pod_configuration(&plain),
            plain
                .units()
                .iter()
                .map(|unit| format!("# {}\n{}", unit.file_name(), unit.render()))
                .collect::<String>()
        );
    }

    #[test]
    fn a_php_settings_change_reaches_reconciliation() {
        // A memory_limit raised in the settings changes the rendered PHP
        // member, so the existing redeposit path catches it: the applied
        // marker records the old rendering and the pod reads as pending
        // again, no dedicated wiring (issue #56).
        let dir = tempfile::tempdir().unwrap();
        let reference_dir = dir.path();
        let pod = plain_pod("phpcfg");
        mark_applied(reference_dir, &pod).unwrap();
        assert!(pods_needing_reconciliation(std::slice::from_ref(&pod), reference_dir).is_empty());

        let mut changed = plain_pod("phpcfg");
        changed.php_config.memory_limit = 512;
        assert_eq!(
            pods_needing_reconciliation(std::slice::from_ref(&changed), reference_dir).len(),
            1,
            "a PHP settings change must re-enter reconciliation"
        );
    }

    #[test]
    fn stale_member_units_keep_only_the_deposited_files() {
        // A member file is stale when a past deposit wrote it and the
        // current spec no longer emits it; a file never deposited has
        // nothing to remove, and other projects' files are untouched.
        let dir = tempfile::tempdir().unwrap();
        let reference_dir = dir.path();
        let pod = ProjectPod {
            project_id: "weird-id".into(),
            replayed_off: false,
            slug: "stale1".into(),
            path: test_tree("/tmp/stale1"),
            webroot: test_tree("/tmp/stale1/public"),
            runtime: Default::default(),
            php_version: "8.4".into(),
            php_config: PhpConfig::default(),
            image: catalog::frankenphp_image("8.4").expect("PHP 8.4 image"),
            container_port: 20001,
            enabled: true,
            octane: false,
            volume_key: "aaaa1111".into(),
            database: Some(ProjectDatabase {
                administrator_password: String::new(),
                engine: DatabaseEngine::MariaDb,
                image: catalog::database_image(DatabaseEngine::MariaDb, "11").unwrap(),
                port: 3306,
                database: "stale1".into(),
                username: "root".into(),
                password: String::new(),
                options: Vec::new(),
                url_scheme: None,
            }),
            schema_connection: None,
            cache: None,
            typesense: false,
            typesense_member: None,
            s3_endpoint: None,
            garage_member: None,
            reverb: None,
        };
        // Deposited before: a stale MySQL volume and a stale cache container,
        // a still-current member, and a file of another project.
        for name in [
            "fadogen-stale1-aaaa1111-mysql8-data.volume",
            "fadogen-stale1-cache.container",
            "fadogen-stale1-aaaa1111-mariadb11-data.volume",
            "fadogen-other-db.container",
        ] {
            std::fs::write(reference_dir.join(name), "").unwrap();
        }

        let stale = stale_member_units(&[pod], reference_dir);

        let names: Vec<String> = stale.iter().map(Quadlet::file_name).collect();
        assert_eq!(
            names,
            [
                "fadogen-stale1-aaaa1111-mysql8-data.volume",
                "fadogen-stale1-cache.container"
            ]
        );
    }

    #[tokio::test]
    async fn the_symfony_dotenv_cascade_overrides_the_base_file() {
        // Symfony's loadEnv layers .env.local and .env.<APP_ENV>[.local]
        // over .env, later files winning, what the app reads natively.
        // A Laravel project simply has none of the override files.
        let (_dir, pool, reference_dir) = setup().await;
        php_repo::set_default_php_version(&pool, "8.4")
            .await
            .unwrap();
        create_project(&pool, "cascade", "8.4", None).await;
        let root = existing_project_path("cascade");
        let root = std::path::Path::new(&root);
        // The cascade is Symfony's loader semantics: gated on the project
        // actually being one.
        std::fs::write(
            root.join("composer.json"),
            r#"{"require":{"symfony/framework-bundle":"^7.2"}}"#,
        )
        .unwrap();
        std::fs::write(
            root.join(".env"),
            "DATABASE_URL=mysql://root@127.0.0.1:3306/base
",
        )
        .unwrap();
        std::fs::write(
            root.join(".env.local"),
            "DATABASE_URL=pgsql://app:pw@127.0.0.1:5433/real
",
        )
        .unwrap();
        std::fs::write(
            root.join(".env.dev"),
            "REDIS_URL=redis://127.0.0.1:6380
",
        )
        .unwrap();

        let pods = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
            .await
            .unwrap()
            .pods;
        std::fs::remove_file(root.join(".env.local")).unwrap();
        std::fs::remove_file(root.join(".env.dev")).unwrap();

        let pod = &pods[0];
        let database = pod.database.as_ref().expect("database derived");
        assert_eq!(database.engine, DatabaseEngine::PostgreSql);
        assert_eq!(database.port, 5433);
        assert_eq!(database.database, "real");
        // The APP_ENV default is dev: .env.dev applied too.
        assert_eq!(pod.cache.as_ref().expect("cache derived").port, 6380);
    }

    #[tokio::test]
    async fn a_symfony_env_dist_is_the_base_when_env_is_absent() {
        // loadEnv loads .env.dist as the base configuration when .env does
        // not exist.
        let (_dir, pool, reference_dir) = setup().await;
        php_repo::set_default_php_version(&pool, "8.4")
            .await
            .unwrap();
        create_project(&pool, "disty", "8.4", None).await;
        let root = existing_project_path("disty");
        let root = std::path::Path::new(&root);
        std::fs::write(
            root.join("composer.json"),
            r#"{"require":{"symfony/framework-bundle":"^7.2"}}"#,
        )
        .unwrap();
        let _ = std::fs::remove_file(root.join(".env"));
        std::fs::write(
            root.join(".env.dist"),
            "DATABASE_URL=pgsql://root@127.0.0.1:5433/disty
",
        )
        .unwrap();

        let pods = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
            .await
            .unwrap()
            .pods;

        let database = pods[0].database.as_ref().expect("database derived");
        assert_eq!(database.engine, DatabaseEngine::PostgreSql);
        assert_eq!(database.port, 5433);
    }

    #[tokio::test]
    async fn a_laravel_project_reads_only_its_base_env() {
        // Laravel loads .env alone: an .env.local left by another tool must
        // not override the derivation of a non-Symfony project.
        let (_dir, pool, reference_dir) = setup().await;
        php_repo::set_default_php_version(&pool, "8.4")
            .await
            .unwrap();
        create_project(&pool, "notsf", "8.4", None).await;
        let root = existing_project_path("notsf");
        let root = std::path::Path::new(&root);
        std::fs::write(root.join(".env"), "DB_CONNECTION=mariadb\nDB_PORT=3306\n").unwrap();
        std::fs::write(root.join(".env.local"), "DB_PORT=9999\n").unwrap();

        let pods = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
            .await
            .unwrap()
            .pods;
        std::fs::remove_file(root.join(".env.local")).unwrap();

        assert_eq!(pods[0].database.as_ref().expect("database").port, 3306);
    }

    #[tokio::test]
    async fn a_passwordless_non_root_mysql_user_is_reconciled_after_bootstrap() {
        let (_dir, pool, reference_dir) = setup().await;
        php_repo::set_default_php_version(&pool, "8.4")
            .await
            .unwrap();
        create_project(&pool, "nopass", "8.4", None).await;
        write_env(
            "nopass",
            "DB_CONNECTION=mariadb\nDB_USERNAME=app\nDB_PASSWORD=\n",
        );

        let pods = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
            .await
            .unwrap()
            .pods;
        let database = pods[0].database.as_ref().unwrap();
        assert_eq!(database.username, "app");
        assert!(database.password.is_empty());
        assert!(!database.administrator_password.is_empty());
    }

    #[tokio::test]
    async fn an_explicit_project_php_version_wins_over_the_default() {
        let (_dir, pool, reference_dir) = setup().await;
        php_repo::set_default_php_version(&pool, "8.4")
            .await
            .unwrap();
        create_project(&pool, "legacy", "8.3", None).await;

        let pods = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
            .await
            .unwrap()
            .pods;

        assert_eq!(pods[0].php_version, "8.3");
        assert_eq!(pods[0].image.tag, "8.3.37-frankenphp-v5.2.4");
    }
}
