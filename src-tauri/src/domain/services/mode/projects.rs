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

use sqlx::SqlitePool;

use crate::domain::projects::Project;
use crate::domain::projects::container_port::ensure_container_port;
use crate::domain::projects::model::VERSION_DEFAULT;
use crate::domain::projects::repository::SqliteProjectRepository;
use crate::domain::services::error::{Result, ServiceError};
use crate::domain::services::php::repository as php_repo;
use crate::domain::units::catalog::{self, ProjectPodSpec};
use crate::domain::units::model::{PinnedImage, Unit};
use crate::domain::units::quadlet::Quadlet;

/// One project as the Container mode runs it, every database and reference
/// state already resolved into plain data.
#[derive(Debug)]
pub struct ProjectPod {
    /// Shell-safe hostname slug, from the project's local URL.
    pub slug: String,
    /// Absolute path of the project tree on the host.
    pub path: PathBuf,
    /// Concrete PHP minor version, the `default` sentinel resolved.
    pub php_version: String,
    /// FrankenPHP image pinned for that version; its existence was checked
    /// during resolution, so the emitter can never come back empty.
    pub image: PinnedImage,
    /// Host loopback port the pod publishes (ADR 0014).
    pub container_port: u16,
    /// Whether the project is switched on (ADR 0017).
    pub enabled: bool,
}

impl ProjectPod {
    /// The emitter's view of this project.
    pub fn spec(&self) -> ProjectPodSpec<'_> {
        ProjectPodSpec {
            slug: &self.slug,
            path: &self.path,
            php_version: &self.php_version,
            container_port: self.container_port,
            enabled: self.enabled,
        }
    }

    /// The Units of this project, pod first (see [`catalog::project_units`]).
    pub fn units(&self) -> Vec<Unit> {
        catalog::project_units(&self.spec())
            .expect("resolution already checked the FrankenPHP image exists")
    }

    /// The systemd service of this project's pod, the one the switch starts
    /// explicitly when the project is switched on.
    pub fn pod_service(&self) -> String {
        catalog::project_pod(&self.spec()).service_name()
    }
}

/// Resolves every project in the database into the pod spec the Container
/// mode deposits. Allocates and persists a published port for projects that
/// never had one (ADR 0014), and refuses the whole resolution when a
/// project's PHP version has no FrankenPHP image: a silent empty deposit
/// would masquerade as a working switch.
///
/// The desired state comes from the host reference copy of the pod file when
/// one exists (its `[Install]` section is the source of truth, ADR 0017). On
/// a project's first deposit the state derives from the Project model:
/// a project living under a watched directory is born switched off, exactly
/// the watcher rule of ADR 0017 that bounds the cost of a watched directory.
/// The model does not record whether a project was created through Spin or
/// detected by the watcher — both carry a `watched_directory_id` — so a
/// Spin-created project caught in a mass switch deposit is born off too,
/// which keeps the ADR's cost bound; when project creation in Container mode
/// deposits its own Units (#50), it will be born on at creation and the
/// reference copy will preserve that state here ever after.
/// Which projects a resolution covers.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ResolveScope {
    /// Every project: the switch gesture, which may first-deposit.
    All,
    /// Only projects whose pod was already deposited (a host reference copy
    /// exists): the app-startup redeposit, which never first-deposits — the
    /// desired state of a never-deposited project comes from a user gesture,
    /// not from launching the app (ADR 0017).
    AlreadyDeposited,
}

pub async fn resolve_project_pods(
    pool: &SqlitePool,
    reference_dir: &Path,
    scope: ResolveScope,
) -> Result<Vec<ProjectPod>> {
    let repo = SqliteProjectRepository::new(pool.clone());
    let projects = repo
        .get_all()
        .await
        .map_err(|e| ServiceError::InvalidInput(e.to_string()))?;

    let mut default_php = None;
    let mut pods = Vec::with_capacity(projects.len());
    for project in projects {
        // A missing tree is a stale row, not a switch blocker: the probe
        // would otherwise recreate the directory through the bind mount or
        // refuse the whole switch. Caddy applies the same tolerance.
        if !Path::new(&project.path).exists() {
            log::warn!(
                "[Mode] Project {} has no tree at {}, its pod is skipped",
                project.name,
                project.path
            );
            continue;
        }
        let slug = slug_from_local_url(&project)?;
        if scope == ResolveScope::AlreadyDeposited && desired_state(reference_dir, &slug)?.is_none()
        {
            continue;
        }
        let php_version = resolve_php_version(pool, &project, &mut default_php).await?;
        let Some(image) = catalog::frankenphp_image(&php_version) else {
            return Err(ServiceError::NoFrankenphpImage {
                name: project.name,
                version: php_version,
            });
        };
        let container_port = ensure_container_port(&repo, &project.id).await?;
        let enabled = desired_state(reference_dir, &slug)?
            .unwrap_or_else(|| project.watched_directory_id.is_none());
        pods.push(ProjectPod {
            slug,
            path: PathBuf::from(project.path),
            php_version,
            image,
            container_port,
            enabled,
        });
    }
    Ok(pods)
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
fn slug_from_local_url(project: &Project) -> Result<String> {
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

/// Whether a project's pod is switched on: its deposited reference copy
/// exists and carries the `[Install]` section (ADR 0017). A project never
/// deposited reads as off — nothing runs for it.
pub fn project_is_switched_on(reference_dir: &Path, slug: &str) -> Result<bool> {
    Ok(desired_state(reference_dir, slug)?.unwrap_or(false))
}

/// Reads the desired state from the host reference copy of the pod file:
/// the presence of its `[Install]` section (ADR 0017). `None` when no
/// reference copy exists — the project was never deposited. Any other read
/// failure propagates: the copy is the source of truth, and treating an
/// unreadable one as never-deposited would silently rewrite it.
fn desired_state(reference_dir: &Path, slug: &str) -> Result<Option<bool>> {
    let file = reference_dir.join(catalog::project_pod_file_name(slug));
    match std::fs::read_to_string(&file) {
        Ok(content) => Ok(Some(content.lines().any(|line| line.trim() == "[Install]"))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(ServiceError::InitFailed(format!(
            "unreadable pod reference copy {}: {e}",
            file.display()
        ))),
    }
}

/// The Units of the project pods currently deposited in the Machine, for the
/// switch back to the Native mode to stop (stop only: nothing here touches
/// the deposited files or the desired state, ADR 0017).
///
/// Deposited means the pod's reference copy exists on the host; a project
/// without one has no pod to stop. Best-effort by nature: a project whose
/// slug or image can no longer be resolved is skipped with a warning (its
/// pod, if any, keeps running and will surface as PortInUse at worst), and
/// when only the member image is unresolvable the pod Unit alone is stopped —
/// stopping a pod's service stops its members.
pub async fn project_stop_units(pool: &SqlitePool, reference_dir: &Path) -> Result<Vec<Unit>> {
    let repo = SqliteProjectRepository::new(pool.clone());
    let projects = repo
        .get_all()
        .await
        .map_err(|e| ServiceError::InvalidInput(e.to_string()))?;

    let mut default_php = None;
    let mut units = Vec::new();
    for project in projects {
        // A pod publishes its port from birth: no port, no pod ever.
        let Some(container_port) = project.container_port else {
            continue;
        };
        let slug = match slug_from_local_url(&project) {
            Ok(slug) => slug,
            Err(e) => {
                log::warn!("[Mode] Project {} skipped at pod stop: {e}", project.name);
                continue;
            }
        };
        if !reference_dir
            .join(catalog::project_pod_file_name(&slug))
            .is_file()
        {
            continue;
        }
        let php_version = resolve_php_version(pool, &project, &mut default_php).await?;
        let path = PathBuf::from(&project.path);
        let spec = ProjectPodSpec {
            slug: &slug,
            path: &path,
            php_version: &php_version,
            container_port,
            // Irrelevant to a stop: only the service names are used.
            enabled: false,
        };
        match catalog::project_units(&spec) {
            Some(project_units) => units.extend(project_units),
            None => units.push(catalog::project_pod(&spec).into()),
        }
    }
    Ok(units)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::projects::container_port::CONTAINER_PORT_RANGE;
    use crate::domain::projects::model::CreateProjectRequest;
    use sqlx::sqlite::SqlitePoolOptions;

    /// A migrated SQLite database in a temp dir, plus a reference directory.
    async fn setup() -> (tempfile::TempDir, SqlitePool, PathBuf) {
        let dir = tempfile::tempdir().expect("temp dir");
        let url = format!(
            "sqlite:{}?mode=rwc",
            dir.path().join("spin.sqlite").display()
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

    /// A real directory for a test project: the resolution skips projects
    /// whose tree is missing, so fictional paths would vanish from specs.
    fn existing_project_path(name: &str) -> String {
        let dir = std::env::temp_dir().join("spin-mode-tests").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        dir.to_string_lossy().into_owned()
    }
    async fn create_project(
        pool: &SqlitePool,
        name: &str,
        php_version: &str,
        watched_directory_id: Option<String>,
    ) -> Project {
        SqliteProjectRepository::new(pool.clone())
            .create(
                CreateProjectRequest {
                    name: name.to_string(),
                    path: existing_project_path(name),
                    watched_directory_id,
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
    async fn resolves_slug_php_port_and_units_from_the_database() {
        let (_dir, pool, reference_dir) = setup().await;
        php_repo::set_default_php_version(&pool, "8.4")
            .await
            .unwrap();
        let created = create_project(&pool, "myapp", VERSION_DEFAULT, None).await;

        let pods = resolve_project_pods(&pool, &reference_dir, ResolveScope::All)
            .await
            .unwrap();

        assert_eq!(pods.len(), 1);
        let pod = &pods[0];
        // The slug comes from the hostname of the local URL, not the name.
        assert_eq!(pod.slug, "myapp");
        assert_eq!(pod.path, Path::new(&existing_project_path("myapp")));
        // The `default` sentinel resolved to the concrete default version.
        assert_eq!(pod.php_version, "8.4");
        assert_eq!(pod.image.tag, "8.4.24-frankenphp");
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
        assert_eq!(names, ["spin-myapp.pod", "spin-myapp-php.container"]);
        assert_eq!(pod.pod_service(), "spin-myapp-pod.service");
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
        create_project(&pool, "kept-on", "8.4", None).await;
        create_project(&pool, "kept-off", "8.4", None).await;
        std::fs::write(
            reference_dir.join("spin-kept-on.pod"),
            "[Pod]\nPodName=spin-kept-on\n\n[Install]\nWantedBy=default.target\n",
        )
        .unwrap();
        std::fs::write(
            reference_dir.join("spin-kept-off.pod"),
            "[Pod]\nPodName=spin-kept-off\n",
        )
        .unwrap();

        let pods = resolve_project_pods(&pool, &reference_dir, ResolveScope::All)
            .await
            .unwrap();

        let by_slug = |slug: &str| pods.iter().find(|p| p.slug == slug).unwrap();
        assert!(by_slug("kept-on").enabled);
        assert!(!by_slug("kept-off").enabled);
    }

    #[tokio::test]
    async fn first_deposit_derives_birth_state_from_the_watched_directory() {
        // No reference copy: first deposit. A project under a watched
        // directory is born switched off (the watcher rule of ADR 0017 that
        // bounds the cost of a watched directory); a project registered
        // outside any watched directory was a deliberate gesture, born on.
        // The model cannot tell a Spin-created project from a
        // watcher-detected one (both carry a watched_directory_id), so a
        // mass switch deposit births both off; creation-time deposit (#50)
        // will birth Spin-created projects on, preserved ever after by the
        // reference copy.
        let (_dir, pool, reference_dir) = setup().await;
        php_repo::set_default_php_version(&pool, "8.4")
            .await
            .unwrap();
        let watched = create_watched_directory(&pool).await;
        create_project(&pool, "detected", "8.4", Some(watched)).await;
        create_project(&pool, "standalone", "8.4", None).await;

        let pods = resolve_project_pods(&pool, &reference_dir, ResolveScope::All)
            .await
            .unwrap();

        let by_slug = |slug: &str| pods.iter().find(|p| p.slug == slug).unwrap();
        assert!(!by_slug("detected").enabled);
        assert!(by_slug("standalone").enabled);
    }

    #[tokio::test]
    async fn a_php_version_without_frankenphp_image_refuses_the_resolution() {
        // 8.2 is installable natively but serversideup publishes no
        // FrankenPHP variant for it: the switch must refuse with a clear
        // error, never deposit silently nothing (review of PR #55).
        let (_dir, pool, reference_dir) = setup().await;
        php_repo::set_default_php_version(&pool, "8.4")
            .await
            .unwrap();
        create_project(&pool, "legacy", "8.2", None).await;

        let err = resolve_project_pods(&pool, &reference_dir, ResolveScope::All)
            .await
            .expect_err("missing image refuses the resolution");

        assert!(matches!(
            err,
            ServiceError::NoFrankenphpImage { name, version }
                if name == "legacy" && version == "8.2"
        ));
    }

    #[tokio::test]
    async fn an_unreadable_reference_copy_refuses_the_resolution() {
        // The reference copy is the source of truth for the desired state:
        // treating a read failure as never-deposited would re-derive the
        // state and silently rewrite the copy. Only NotFound means that.
        let (_dir, pool, reference_dir) = setup().await;
        php_repo::set_default_php_version(&pool, "8.4")
            .await
            .unwrap();
        create_project(&pool, "myapp", "8.4", None).await;
        // A directory under the pod file's name: readable as a path, not as
        // a file — any error but NotFound must surface.
        std::fs::create_dir(reference_dir.join("spin-myapp.pod")).unwrap();

        let err = resolve_project_pods(&pool, &reference_dir, ResolveScope::All)
            .await
            .expect_err("unreadable reference copy surfaces");
        assert!(matches!(err, ServiceError::InitFailed(d) if d.contains("spin-myapp.pod")));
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

        let pods = resolve_project_pods(&pool, &reference_dir, ResolveScope::All)
            .await
            .unwrap();
        assert_eq!(pods.len(), 1);
        assert_eq!(pods[0].slug, "alive");
    }

    #[tokio::test]
    async fn startup_scope_covers_only_already_deposited_projects() {
        // The app-startup redeposit never first-deposits: the desired state
        // of a never-deposited project comes from a user gesture (ADR 0017),
        // and no port is allocated behind the user's back.
        let (_dir, pool, reference_dir) = setup().await;
        php_repo::set_default_php_version(&pool, "8.4")
            .await
            .unwrap();
        create_project(&pool, "deposited", "8.4", None).await;
        let fresh = create_project(&pool, "fresh", "8.4", None).await;
        std::fs::write(
            reference_dir.join("spin-deposited.pod"),
            "[Pod]\nPodName=spin-deposited\n\n[Install]\nWantedBy=default.target\n",
        )
        .unwrap();

        let pods = resolve_project_pods(&pool, &reference_dir, ResolveScope::AlreadyDeposited)
            .await
            .unwrap();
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
                },
                "https://Weird_Url.example.com",
                "8.4",
            )
            .await
            .unwrap();

        let err = resolve_project_pods(&pool, &reference_dir, ResolveScope::All)
            .await
            .expect_err("unusable local URL surfaces");

        assert!(matches!(err, ServiceError::InvalidInput(d) if d.contains("local URL")));
    }

    /// Persists a container port for `id`, as a past switch would have.
    async fn claim_port(pool: &SqlitePool, id: &str, port: u16) {
        assert!(
            SqliteProjectRepository::new(pool.clone())
                .try_claim_container_port(id, port)
                .await
                .expect("claim port")
        );
    }

    #[tokio::test]
    async fn stop_units_cover_the_deposited_pods_only() {
        // Deposited means the pod's reference copy exists on the host: a
        // project created while in Container mode (no deposit yet) or one
        // that never had a port has no pod to stop.
        let (_dir, pool, reference_dir) = setup().await;
        php_repo::set_default_php_version(&pool, "8.4")
            .await
            .unwrap();
        let deposited = create_project(&pool, "deposited", "8.4", None).await;
        let undeposited = create_project(&pool, "undeposited", "8.4", None).await;
        create_project(&pool, "portless", "8.4", None).await;
        claim_port(&pool, &deposited.id, 20101).await;
        claim_port(&pool, &undeposited.id, 20102).await;
        std::fs::write(reference_dir.join("spin-deposited.pod"), "[Pod]\n").unwrap();

        let units = project_stop_units(&pool, &reference_dir).await.unwrap();

        let names: Vec<String> = units.iter().map(Quadlet::file_name).collect();
        assert_eq!(
            names,
            ["spin-deposited.pod", "spin-deposited-php.container"]
        );
    }

    #[tokio::test]
    async fn stop_units_fall_back_to_the_pod_alone_without_frankenphp_image() {
        // A deposited pod whose PHP version lost its FrankenPHP image (the
        // version changed while in Container mode) must still be stoppable:
        // stopping a pod's service stops its members.
        let (_dir, pool, reference_dir) = setup().await;
        php_repo::set_default_php_version(&pool, "8.4")
            .await
            .unwrap();
        let legacy = create_project(&pool, "legacy", "8.2", None).await;
        claim_port(&pool, &legacy.id, 20103).await;
        std::fs::write(reference_dir.join("spin-legacy.pod"), "[Pod]\n").unwrap();

        let units = project_stop_units(&pool, &reference_dir).await.unwrap();

        let names: Vec<String> = units.iter().map(Quadlet::file_name).collect();
        assert_eq!(names, ["spin-legacy.pod"]);
    }

    #[tokio::test]
    async fn an_explicit_project_php_version_wins_over_the_default() {
        let (_dir, pool, reference_dir) = setup().await;
        php_repo::set_default_php_version(&pool, "8.4")
            .await
            .unwrap();
        create_project(&pool, "legacy", "8.3", None).await;

        let pods = resolve_project_pods(&pool, &reference_dir, ResolveScope::All)
            .await
            .unwrap();

        assert_eq!(pods[0].php_version, "8.3");
        assert_eq!(pods[0].image.tag, "8.3.33-frankenphp");
    }
}
