use super::{
    CacheEngine, DatabaseEngine, assert_shell_safe_slug, cache_majors, database_majors,
    project_pod_unit_name,
};

/// Every engine key of a database, in the fixed order the stale-member
/// complement relies on.
const DATABASE_ENGINES: &[DatabaseEngine] = &[
    DatabaseEngine::MariaDb,
    DatabaseEngine::MySql,
    DatabaseEngine::PostgreSql,
];
const CACHE_ENGINES: &[CacheEngine] = &[CacheEngine::Redis, CacheEngine::Valkey];

pub(crate) fn database_engine_key(engine: DatabaseEngine) -> &'static str {
    match engine {
        DatabaseEngine::MariaDb => "mariadb",
        DatabaseEngine::MySql => "mysql",
        DatabaseEngine::PostgreSql => "postgresql",
    }
}

pub(super) fn cache_engine_key(engine: CacheEngine) -> &'static str {
    match engine {
        CacheEngine::Redis => "redis",
        CacheEngine::Valkey => "valkey",
    }
}

/// Volume keys of the Typesense and Garage members. No major in them, unlike
/// the engines above: both servers open the data directory of their previous
/// release in place, and nothing native sits across from these members for a
/// rule of same version to hold (ADR 0025).
pub(super) const TYPESENSE_VOLUME_KEY: &str = "typesense";
pub(super) const GARAGE_CONFIG_VOLUME_KEY: &str = "garageconfig";
pub(super) const GARAGE_META_VOLUME_KEY: &str = "garagemeta";
pub(super) const GARAGE_DATA_VOLUME_KEY: &str = "garage";
pub(super) const BUILD_VOLUME_KEY: &str = "build";
const SHARED_MEMBER_VOLUME_KEYS: &[&str] = &[
    BUILD_VOLUME_KEY,
    TYPESENSE_VOLUME_KEY,
    GARAGE_CONFIG_VOLUME_KEY,
    GARAGE_META_VOLUME_KEY,
    GARAGE_DATA_VOLUME_KEY,
];

/// Every engine-and-major key a project's volumes may be named after, in
/// the fixed order the stale-member complement relies on. Built once: the
/// name predicates below run per file over a whole reference directory.
pub(super) fn member_volume_keys() -> &'static [String] {
    static KEYS: std::sync::LazyLock<Vec<String>> = std::sync::LazyLock::new(|| {
        let databases = DATABASE_ENGINES.iter().flat_map(|engine| {
            database_majors(*engine)
                .map(move |major| volume_engine_key(database_engine_key(*engine), major))
        });
        let caches = CACHE_ENGINES.iter().flat_map(|engine| {
            cache_majors(*engine)
                .map(move |major| volume_engine_key(cache_engine_key(*engine), major))
        });
        databases
            .chain(caches)
            .chain(SHARED_MEMBER_VOLUME_KEYS.iter().map(ToString::to_string))
            .collect()
    });
    &KEYS
}

/// The engine-and-major segment of a volume name. A server refuses a data
/// directory another major initialized, so the major is part of the key and
/// not only of the image (ADR 0025).
pub(super) fn volume_engine_key(engine_key: &str, major: &str) -> String {
    format!("{engine_key}{major}")
}

/// Unit name of a project's data volume, keyed by the project's persistent
/// identity and by engine and major.
pub(crate) fn member_volume_name(slug: &str, volume_key: &str, engine_key: &str) -> String {
    assert_shell_safe_slug(slug);
    assert_shell_safe_volume_key(volume_key);
    assert_shell_safe_volume_key(engine_key);
    format!(
        "{}-{volume_key}-{engine_key}-data",
        project_pod_unit_name(slug)
    )
}

pub(crate) fn valid_volume_key(volume_key: &str) -> bool {
    !volume_key.is_empty()
        && volume_key
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
}

/// Asserts the volume key is shell-safe, like the slug: it lands in Unit
/// names that reach remote shell command lines.
pub(super) fn assert_shell_safe_volume_key(volume_key: &str) {
    assert!(
        valid_volume_key(volume_key),
        "volume key {volume_key:?} is not shell-safe ([a-z0-9] only)"
    );
}

/// Name of the volume a project's Garage member reads its configuration
/// from, which a gesture writes before the pod starts.
pub fn project_garage_config_volume_name(slug: &str, volume_key: &str) -> String {
    member_volume_name(slug, volume_key, GARAGE_CONFIG_VOLUME_KEY)
}
