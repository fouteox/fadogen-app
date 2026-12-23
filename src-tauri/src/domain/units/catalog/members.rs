use super::{
    CacheEngine, ContainerUnit, DatabaseEngine, EnvVar, GARAGE_CONFIG_VOLUME_KEY,
    GARAGE_DATA_VOLUME_KEY, GARAGE_MEMBER_CONFIG_DIR, GARAGE_MEMBER_CONFIG_PATH,
    GARAGE_MEMBER_DATA_DIR, GARAGE_MEMBER_META_DIR, GARAGE_META_VOLUME_KEY, POSTGRESQL_ADMIN_ROLE,
    PROJECT_START_TIMEOUT_SECONDS, PinnedImage, ProjectDatabase, ProjectPodSpec, RestartPolicy,
    TYPESENSE_VOLUME_KEY, VolumeMount, VolumeUnit, cache_engine_key, database_engine_key,
    image_major, member_volume_name, project_pod_unit_name, volume_engine_key,
};

/// Where the database image mounts its data directory. PostgreSQL moved the
/// volume up from /var/lib/postgresql/data to /var/lib/postgresql in its 18
/// image, whose PGDATA became /var/lib/postgresql/18/docker; the mysqld and
/// mariadbd images keep one path across every major.
fn database_data_mount(engine: DatabaseEngine, major: &str) -> &'static str {
    match engine {
        DatabaseEngine::MariaDb | DatabaseEngine::MySql => "/var/lib/mysql",
        DatabaseEngine::PostgreSql => {
            if major.parse::<u32>().is_ok_and(|major| major >= 18) {
                "/var/lib/postgresql"
            } else {
                "/var/lib/postgresql/data"
            }
        }
    }
}

/// A stateful member of the project pod plus its named data volume: shared
/// shape of the database and cache emitters. The data lives in the named
/// volume of the Machine, never a bind mount (ADR 0016), and the explicit
/// VolumeName survives the project's deletion (ADR 0017). The volume is
/// keyed by engine, never by role: an engine change must not mount the
/// previous engine's datadir, whose on-disk format it cannot read. As a pod
/// member the container publishes no port and joins no network (ADR 0013).
pub(super) fn stateful_member(
    spec: &ProjectPodSpec,
    role: &str,
    role_label: &str,
    engine_key: &str,
    image: &PinnedImage,
    data_mount: &str,
) -> (VolumeUnit, ContainerUnit) {
    let pod_name = project_pod_unit_name(spec.slug);
    let name = format!("{pod_name}-{role}");
    let volume_name = member_volume_name(spec.slug, spec.volume_key, engine_key);

    let mut volume = VolumeUnit::new(&volume_name);
    volume.description = Some(format!("Fadogen project {} {role_label} data", spec.slug));
    volume.volume_name = Some(volume_name.clone());

    let mut unit = ContainerUnit::new(&name, image.clone());
    unit.description = Some(format!("Fadogen project {} {role_label}", spec.slug));
    unit.container_name = Some(name);
    unit.pod = Some(pod_name);
    unit.volumes = vec![VolumeMount::unit(volume_name, data_mount)];
    unit.restart = Some(RestartPolicy::Always);
    unit.start_timeout_seconds = Some(PROJECT_START_TIMEOUT_SECONDS);
    (volume, unit)
}

/// The project's database member and its named data volume, `None` when the
/// project has none (SQLite, or no database in its `.env`).
///
/// The member listens on the `.env`'s `DB_PORT` inside the pod's shared
/// network namespace, mariadbd and mysqld honour `MYSQL_TCP_PORT`, postgres
/// honours `PGPORT`, so the `.env` stays identical between the two modes.
/// The image bootstraps a stable administrator; the active reconciliation
/// creates the application identity. Migrations stay the developer's gesture.
pub fn project_database(spec: &ProjectPodSpec) -> Option<(VolumeUnit, ContainerUnit)> {
    let database = spec.database?;
    let major = image_major(&database.image.tag);
    let (volume, mut unit) = stateful_member(
        spec,
        "db",
        "database",
        &volume_engine_key(database_engine_key(database.engine), major),
        &database.image,
        database_data_mount(database.engine, major),
    );
    unit.environment = database_environment(database);
    // Numeric loopback app accounts remain distinct from root@localhost,
    // even when the application itself uses the name root.
    unit.exec = match database.engine {
        DatabaseEngine::MariaDb => Some("mariadbd --skip-name-resolve".into()),
        DatabaseEngine::MySql => Some("mysqld --skip-name-resolve".into()),
        DatabaseEngine::PostgreSql => None,
    };
    Some((volume, unit))
}

/// The image's bootstrap environment, independent of the application
/// identity that active reconciliation aligns against an existing volume.
fn database_environment(database: &ProjectDatabase) -> Vec<EnvVar> {
    let port = database.port.to_string();
    match database.engine {
        DatabaseEngine::MariaDb | DatabaseEngine::MySql => {
            let prefix = if database.engine == DatabaseEngine::MariaDb {
                "MARIADB"
            } else {
                "MYSQL"
            };
            vec![
                EnvVar::new("MYSQL_TCP_PORT", port),
                EnvVar::new(
                    format!("{prefix}_ROOT_PASSWORD"),
                    &database.administrator_password,
                ),
                EnvVar::new(format!("{prefix}_ROOT_HOST"), "localhost"),
            ]
        }
        DatabaseEngine::PostgreSql => vec![
            EnvVar::new("PGPORT", port),
            EnvVar::new("POSTGRES_DB", "postgres"),
            EnvVar::new("POSTGRES_USER", POSTGRESQL_ADMIN_ROLE),
            EnvVar::new("POSTGRES_PASSWORD", &database.administrator_password),
            EnvVar::new(
                "POSTGRES_INITDB_ARGS",
                "--auth-host=scram-sha-256 --auth-local=trust",
            ),
        ],
    }
}

/// The project's cache member and its named data volume, `None` when the
/// project has none.
///
/// Neither image has a port env: `Exec=` replaces the image CMD to pass
/// `--port`, so the member listens on the `.env`'s `REDIS_PORT` inside the
/// pod. `/data` is the image workdir where the dump lands.
pub fn project_cache(spec: &ProjectPodSpec) -> Option<(VolumeUnit, ContainerUnit)> {
    let cache = spec.cache?;
    let server = match cache.engine {
        CacheEngine::Redis => "redis-server",
        CacheEngine::Valkey => "valkey-server",
    };
    let (volume, mut unit) = stateful_member(
        spec,
        "cache",
        "cache",
        &volume_engine_key(
            cache_engine_key(cache.engine),
            image_major(&cache.image.tag),
        ),
        &cache.image,
        "/data",
    );
    let mut exec = format!("{server} --port {}", cache.port);
    // Credential words are quoted by the renderer's rules: whitespace,
    // quotes and control characters survive systemd's Exec= splitting.
    if !cache.username.is_empty() {
        // Laravel sends `AUTH user pass` for an ACL user, which requirepass
        // alone (the default user) rejects: the server is started with the
        // matching ACL user, full access like the native single-user setup.
        let credential = if cache.password.is_empty() {
            "nopass".to_string()
        } else {
            format!(">{}", cache.password)
        };
        exec.push_str(" --user ");
        exec.push_str(&super::super::quadlet::quote_word(&cache.username));
        exec.push_str(" on ");
        exec.push_str(&super::super::quadlet::quote_word(&credential));
        exec.push_str(" ~* &* +@all");
    } else if !cache.password.is_empty() {
        exec.push_str(" --requirepass ");
        exec.push_str(&super::super::quadlet::quote_word(&cache.password));
    }
    unit.exec = Some(exec);
    Some((volume, unit))
}

/// The project's Typesense member and its named data volume, `None` on a
/// platform whose native Typesense the pod joins on the gateway.
///
/// The image's entrypoint is the server, so `Exec=` carries its flags alone.
/// The member listens on the `.env`'s `TYPESENSE_PORT` inside the pod, under
/// the key every Fadogen `.env` carries, the native server's own.
pub fn project_typesense(spec: &ProjectPodSpec) -> Option<(VolumeUnit, ContainerUnit)> {
    let typesense = spec.typesense_member?;
    let (volume, mut unit) = stateful_member(
        spec,
        "typesense",
        "Typesense",
        TYPESENSE_VOLUME_KEY,
        &typesense.image,
        "/data",
    );
    unit.exec = Some(format!(
        "--data-dir=/data --api-key={} --api-port={} --enable-cors",
        crate::domain::services::typesense::model::TYPESENSE_API_KEY,
        typesense.port
    ));
    Some((volume, unit))
}

/// The project's Garage member and its three named volumes, configuration
/// first, `None` on a platform whose native Garage the pod joins on the
/// gateway.
///
/// The image holds the `garage` binary and nothing else, no shell and no
/// default configuration: the server reads the file a gesture wrote into
/// the configuration volume.
pub fn project_garage(spec: &ProjectPodSpec) -> Option<(Vec<VolumeUnit>, ContainerUnit)> {
    let garage = spec.garage_member?;
    let (data, mut unit) = stateful_member(
        spec,
        "garage",
        "Garage",
        GARAGE_DATA_VOLUME_KEY,
        &garage.image,
        GARAGE_MEMBER_DATA_DIR,
    );
    let mut volumes = Vec::with_capacity(3);
    let mut mounts = Vec::with_capacity(3);
    for (key, label, target) in [
        (
            GARAGE_CONFIG_VOLUME_KEY,
            "configuration",
            GARAGE_MEMBER_CONFIG_DIR,
        ),
        (GARAGE_META_VOLUME_KEY, "metadata", GARAGE_MEMBER_META_DIR),
    ] {
        let name = member_volume_name(spec.slug, spec.volume_key, key);
        let mut volume = VolumeUnit::new(&name);
        volume.description = Some(format!("Fadogen project {} Garage {label}", spec.slug));
        volume.volume_name = Some(name.clone());
        volumes.push(volume);
        mounts.push(VolumeMount::unit(name, target));
    }
    volumes.push(data);
    mounts.append(&mut unit.volumes);
    unit.volumes = mounts;
    unit.exec = Some(format!("/garage -c {GARAGE_MEMBER_CONFIG_PATH} server"));
    Some((volumes, unit))
}

/// Every member of the pod besides the PHP one, each with the volumes it
/// mounts, in deposit order.
pub(super) fn project_members(spec: &ProjectPodSpec) -> Vec<(Vec<VolumeUnit>, ContainerUnit)> {
    let single = |pair: Option<(VolumeUnit, ContainerUnit)>| {
        pair.map(|(volume, container)| (vec![volume], container))
    };
    [
        single(project_database(spec)),
        single(project_cache(spec)),
        single(project_typesense(spec)),
        project_garage(spec),
    ]
    .into_iter()
    .flatten()
    .collect()
}
