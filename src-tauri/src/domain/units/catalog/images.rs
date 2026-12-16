use super::{CacheEngine, DatabaseEngine, PinnedImage};

/// serversideup/php, the base image of every project's application container
/// (ADR 0014, FrankenPHP variant in classic mode).
pub const FRANKENPHP_IMAGE_REPOSITORY: &str = "docker.io/serversideup/php";

/// PHP minor version to FrankenPHP image tag, bumped by Fadogen releases
/// (ADR 0015). The tag names both the PHP patch and the serversideup GitHub
/// release: a bare `X.Y.Z-frankenphp` tag is an alias of `X.Y-frankenphp`
/// that serversideup's weekly rebuild rewrites, and only the `-vX.Y.Z`
/// suffix, written once by the release event, pins the image. The PHP patch
/// is therefore the one current at that serversideup release, not the newest
/// one. serversideup publishes the FrankenPHP variant for these PHP lines
/// only; no 8.2 image exists, and 8.6 only from the v5 line on.
pub(super) const FRANKENPHP_IMAGE_TAGS: &[(&str, &str)] = &[
    ("8.3", "8.3.37-frankenphp-v5.2.4"),
    ("8.4", "8.4.28-frankenphp-v5.2.4"),
    ("8.5", "8.5.13-frankenphp-v5.2.4"),
    ("8.6", "8.6.0-frankenphp-v5.2.4"),
];

/// The FrankenPHP image pinned for `php_version` (a minor version such as
/// `8.4`). `None` when no FrankenPHP image exists for that version.
pub fn frankenphp_image(php_version: &str) -> Option<PinnedImage> {
    FRANKENPHP_IMAGE_TAGS
        .iter()
        .find(|(version, _)| *version == php_version)
        .map(|(_, tag)| PinnedImage::new(FRANKENPHP_IMAGE_REPOSITORY, *tag))
}

/// HTTP port FrankenPHP listens on inside the container: the serversideup
/// image default (`CADDY_HTTP_PORT`), unprivileged.
pub const FRANKENPHP_HTTP_PORT: u16 = 8080;

/// Official images of the stateful project members, pinned to a full patch
/// release and bumped by Fadogen releases (ADR 0015). Here the patch tag is
/// the pin, published once, unlike the serversideup tags above.
///
/// One line per major the native side offers, because a project's member
/// carries the image of the major that project uses natively (ADR 0025) and
/// a logical copy at the switch needs the same major on both sides. The
/// majors are those of the service metadata Fadogen downloads; each tag is
/// the current patch of its major and publishes a linux/arm64 variant,
/// checked on the registry when it is written (ADR 0012, the default
/// provider emulates no amd64).
///
/// The patch matters too when the copy goes from native to pod: the dump
/// is read by the member's client, so a member older than the native
/// server can miss what a newer patch writes. PostgreSQL 15.20, 16.16,
/// 17.12 and 18.7 keep a reserved `pg_attver` column option that an
/// older `pg_dump` dumps as is and an older server refuses to load; from
/// those releases on, `pg_dump` strips it and the server drops it.
pub const MARIADB_IMAGE_REPOSITORY: &str = "docker.io/library/mariadb";
pub(super) const MARIADB_IMAGE_TAGS: &[(&str, &str)] =
    &[("10", "10.11.19"), ("11", "11.8.9"), ("12", "12.3.3")];
pub const MYSQL_IMAGE_REPOSITORY: &str = "docker.io/library/mysql";
pub(super) const MYSQL_IMAGE_TAGS: &[(&str, &str)] = &[("8", "8.4.13"), ("9", "9.7.4")];
pub const POSTGRESQL_ADMIN_ROLE: &str = "_fadogen_admin";
pub const POSTGRESQL_IMAGE_REPOSITORY: &str = "docker.io/library/postgres";
pub(super) const POSTGRESQL_IMAGE_TAGS: &[(&str, &str)] = &[
    ("15", "15.20"),
    ("16", "16.16"),
    ("17", "17.12"),
    ("18", "18.7"),
    ("19", "19.0"),
];
pub const REDIS_IMAGE_REPOSITORY: &str = "docker.io/library/redis";
pub(super) const REDIS_IMAGE_TAGS: &[(&str, &str)] = &[("8", "8.12.1")];
pub const VALKEY_IMAGE_REPOSITORY: &str = "docker.io/valkey/valkey";
pub(super) const VALKEY_IMAGE_TAGS: &[(&str, &str)] = &[("9", "9.2.1")];

/// Images of the two shared services that become pod members where the
/// platform has no native build of them (ADR 0025), pinned like the rest.
/// One tag each, no table of majors: nothing native sits across from these
/// members, so no rule of same version picks among several. Both tags were
/// checked on their registry when they were written, linux/arm64 variant
/// included. Garage prefixes its release tags with `v`.
pub const TYPESENSE_IMAGE_REPOSITORY: &str = "docker.io/typesense/typesense";
const TYPESENSE_IMAGE_TAG: &str = "30.1";
pub const GARAGE_IMAGE_REPOSITORY: &str = "docker.io/dxflrs/garage";
const GARAGE_IMAGE_TAG: &str = "v2.4.1";

/// The image of a project's Typesense member.
pub fn typesense_image() -> PinnedImage {
    PinnedImage::new(TYPESENSE_IMAGE_REPOSITORY, TYPESENSE_IMAGE_TAG)
}

/// The image of a project's Garage member.
pub fn garage_image() -> PinnedImage {
    PinnedImage::new(GARAGE_IMAGE_REPOSITORY, GARAGE_IMAGE_TAG)
}

/// Constructed in const contexts so an empty catalog fails compilation.
struct ImageSeries {
    repository: &'static str,
    tags: &'static [(&'static str, &'static str)],
    latest: (&'static str, &'static str),
}

impl ImageSeries {
    const fn new(repository: &'static str, tags: &'static [(&'static str, &'static str)]) -> Self {
        assert!(!tags.is_empty(), "each image series needs a pinned version");
        let latest = tags[tags.len() - 1];
        Self {
            repository,
            tags,
            latest,
        }
    }

    fn image(&self, major: &str) -> Option<PinnedImage> {
        self.tags
            .iter()
            .find(|(pinned, _)| *pinned == major)
            .map(|(_, tag)| PinnedImage::new(self.repository, *tag))
    }
}

fn database_images(engine: DatabaseEngine) -> ImageSeries {
    match engine {
        DatabaseEngine::MariaDb => {
            const { ImageSeries::new(MARIADB_IMAGE_REPOSITORY, MARIADB_IMAGE_TAGS) }
        }
        DatabaseEngine::MySql => {
            const { ImageSeries::new(MYSQL_IMAGE_REPOSITORY, MYSQL_IMAGE_TAGS) }
        }
        DatabaseEngine::PostgreSql => {
            const { ImageSeries::new(POSTGRESQL_IMAGE_REPOSITORY, POSTGRESQL_IMAGE_TAGS) }
        }
    }
}

/// The image pinned for `major` of `engine`. `None` when the catalog pins
/// no image for that major: the project that asks for it is refused alone
/// (ADR 0025).
pub fn database_image(engine: DatabaseEngine, major: &str) -> Option<PinnedImage> {
    database_images(engine).image(major)
}

/// The repository and the pinned majors of a cache engine.
fn cache_images(engine: CacheEngine) -> ImageSeries {
    match engine {
        CacheEngine::Redis => const { ImageSeries::new(REDIS_IMAGE_REPOSITORY, REDIS_IMAGE_TAGS) },
        CacheEngine::Valkey => {
            const { ImageSeries::new(VALKEY_IMAGE_REPOSITORY, VALKEY_IMAGE_TAGS) }
        }
    }
}

/// Any pinned image, for the removal paths that build a [`ContainerUnit`]
/// only to read its file name back: a removal never pulls, and no image of
/// a definition Fadogen has stopped honouring may be spelled out by hand.
pub fn removal_placeholder_image() -> PinnedImage {
    PinnedImage::new(MARIADB_IMAGE_REPOSITORY, MARIADB_IMAGE_TAGS[0].1)
}

/// [`database_image`] for a cache engine.
pub fn cache_image(engine: CacheEngine, major: &str) -> Option<PinnedImage> {
    cache_images(engine).image(major)
}

/// The highest major the catalog pins an image for, which a project with no
/// native instance of its engine takes (ADR 0025). The tables are written in
/// ascending major order, asserted by the tag lock test.
pub fn highest_database_major(engine: DatabaseEngine) -> &'static str {
    database_images(engine).latest.0
}

/// Every major the catalog pins an image for, in ascending order, which a
/// bench of the real images walks.
pub fn database_majors(engine: DatabaseEngine) -> impl Iterator<Item = &'static str> {
    database_images(engine).tags.iter().map(|(major, _)| *major)
}

pub(super) fn cache_majors(engine: CacheEngine) -> impl Iterator<Item = &'static str> {
    cache_images(engine).tags.iter().map(|(major, _)| *major)
}

pub fn highest_cache_major(engine: CacheEngine) -> &'static str {
    cache_images(engine).latest.0
}

/// The server version used when the project has no native instance.
pub fn latest_database_tag(engine: DatabaseEngine) -> &'static str {
    database_images(engine).latest.1
}

/// The major an image tag names: everything before its first dot. Every
/// pinned tag begins with its own major (locked by the tag test), so the
/// resolved image of a member carries the major its volume and its data
/// mount are keyed by.
pub fn image_major(tag: &str) -> &str {
    tag.split('.').next().unwrap_or(tag)
}

/// The cache engine AND major a deposited member's rendering records, read
/// off its `Image=` line: the reference copy IS the state, exactly as its
/// `[Install]` section is the desired state (ADR 0017). The major travels
/// with the engine because the member's volume is keyed by both, reading
/// the flavour back but not the major would move a living member's data
/// directory the day a second major is pinned for its engine. `None` when
/// the rendering names no image this catalog pins.
pub fn cache_member_of_deposit(content: &str) -> Option<(CacheEngine, String)> {
    member_image_of_deposit(content).and_then(|(repository, tag)| {
        cache_engine_of_repository(repository).map(|engine| (engine, image_major(tag).to_string()))
    })
}

/// The database engine AND major a deposited member's rendering records,
/// exactly as [`cache_member_of_deposit`] reads the cache's. What the member
/// actually runs is what decides whether the project's data can cross at a
/// switch: the copy only travels between the same version (ADR 0025).
pub fn database_member_of_deposit(content: &str) -> Option<(DatabaseEngine, String)> {
    member_image_of_deposit(content).and_then(|(repository, tag)| {
        database_engine_of_repository(repository)
            .map(|engine| (engine, image_major(tag).to_string()))
    })
}

/// The `Image=` reference a deposited member's rendering names, split into
/// its repository and its tag.
fn member_image_of_deposit(content: &str) -> Option<(&str, &str)> {
    content
        .lines()
        .find_map(|line| line.trim().strip_prefix("Image="))
        .and_then(|reference| reference.trim().rsplit_once(':'))
}

/// The database engine an image repository belongs to, `None` for a
/// repository the catalog does not pin.
fn database_engine_of_repository(repository: &str) -> Option<DatabaseEngine> {
    match repository {
        MARIADB_IMAGE_REPOSITORY => Some(DatabaseEngine::MariaDb),
        MYSQL_IMAGE_REPOSITORY => Some(DatabaseEngine::MySql),
        POSTGRESQL_IMAGE_REPOSITORY => Some(DatabaseEngine::PostgreSql),
        _ => None,
    }
}

/// The cache engine an image repository belongs to, `None` for a repository
/// the catalog does not pin. This is how the cache engine of an already
/// deposited member is read back: the reference copy IS the state, exactly
/// as its `[Install]` section is the desired state (ADR 0017).
pub fn cache_engine_of_repository(repository: &str) -> Option<CacheEngine> {
    match repository {
        REDIS_IMAGE_REPOSITORY => Some(CacheEngine::Redis),
        VALKEY_IMAGE_REPOSITORY => Some(CacheEngine::Valkey),
        _ => None,
    }
}
