use super::*;

/// The installed native services, read once per resolution and only when a
/// project actually has a stateful member: with none, an unreadable service
/// row cannot affect the resolution.
async fn installed_services<'a>(
    pool: &SqlitePool,
    cached: &'a mut Option<Vec<ServiceVersion>>,
) -> Result<&'a [ServiceVersion]> {
    match cached {
        Some(services) => Ok(services),
        None => {
            let services = datastore_repo::get_all_services(pool)
                .await
                .map_err(|e| ServiceError::InvalidInput(e.to_string()))?;
            Ok(cached.insert(services))
        }
    }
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
pub(super) fn member_is_decided(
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

/// The project's database member, its major settled by [`database_major`]:
/// that major settles the image, the volume name and the data mount
/// (ADR 0025), and one the catalog pins no image for refuses this project
/// alone rather than moving its rows to another volume.
pub(super) async fn resolve_database(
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
        administrator_password: crate::domain::services::mode::database::administrator_password(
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
        foreign_url: derived.foreign_url,
    };
    crate::domain::services::mode::database::validate(&database)?;
    Ok(database)
}

/// The project's cache member, its engine settled by [`resolve_cache`].
pub(super) async fn resolve_cache_member(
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
pub(super) fn deposited_cache_member(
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
