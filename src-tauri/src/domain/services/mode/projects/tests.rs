use super::*;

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

/// The reference copy of a shared member as the deposit writes it, which
/// names the volume of the project it belongs to.
fn member_copy(slug: &str, key: &str, volume: &str) -> String {
    format!("[Container]\nVolume=fadogen-{slug}-{key}-{volume}-data.volume:/data\n")
}

/// A resolved pod for the pure reference-comparison tests, no database
/// involved.
fn plain_pod(slug: &str) -> ProjectPod {
    ProjectPod {
        project_id: format!("{slug}-id"),
        replayed_off: false,
        slug: slug.into(),
        path: test_tree(&format!("/tmp/{slug}")),
        mount: ProjectMount::resolve(
            Platform::MACOS_ARM64,
            &test_tree(&format!("/tmp/{slug}")),
            &test_tree(&format!("/tmp/{slug}/public")),
        )
        .unwrap(),
        server: crate::domain::projects::server::ProjectServer::Php,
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

/// The `--volume` value of the write probe run on `platform` for `pod`,
/// as `podman` receives it.
async fn probe_volume_on(platform: Platform, pod: &ProjectPod) -> String {
    use crate::infra::podman::fake::ScriptedPodman;
    let podman = ScriptedPodman::on(platform.podman_channel())
        .ssh_output(crate::infra::podman::CommandOutput::default());
    // The host side of the round trip is not arranged: only the
    // recorded command matters here.
    let _ =
        super::super::probe::probe_project_write(&podman, platform, &pod.path, &pod.image).await;
    let calls = podman.calls();
    let [call] = calls.as_slice() else {
        panic!("one probe command expected, got {calls:?}");
    };
    call.script_var("VOLUME")
        .expect("the probe mounts the project")
}

mod birth;
mod desired;
mod dotenv;
mod engines;
mod environment;
mod errors;
mod observations;
mod orphans;
mod platform;
mod ports;
mod reconciliation;
mod removal;
mod resolution;
mod shared;
mod tombstones;
