use super::*;

pub(super) async fn resolve_pod(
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
    let (path, mount) = named_tree(Platform::current(), Path::new(&project.path))?;
    let (image, php_settings) = if let Some(image) = catalog::compiled_image(project.server) {
        (image, PhpConfig::default())
    } else {
        let php_version = resolve_php_version(pool, project, &mut shared.default_php).await?;
        // The user's native PHP settings travel into the container's PHP_*
        // variables (issue #56). A missing php.ini resolves to the defaults; an
        // unreadable one refuses the resolution, depositing defaults over the
        // user's real settings would silently drop them.
        let php_settings = php_config::parse_php_config_in(php_settings_root, &php_version)?;
        let Some(image) = catalog::frankenphp_image(&php_version) else {
            return Err(ServiceError::NoFrankenphpImage {
                name: project.name.clone(),
                version: php_version,
            });
        };
        (image, php_settings)
    };
    let container_port = ensure_container_port(repo, &project.id).await?;
    let derived = project_services(project)?;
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
        if project.server.is_compiled() {
            "application"
        } else {
            "PHP"
        },
        database.as_ref(),
        cache.as_ref(),
        typesense_member.as_ref(),
        garage_member.as_ref(),
    )?;
    Ok(ProjectPod {
        project_id: project.id.clone(),
        replayed_off,
        slug,
        path,
        mount,
        server: project.server,
        php_config: php_settings,
        image,
        container_port,
        enabled,
        octane: !project.server.is_compiled() && project.octane,
        volume_key,
        database,
        schema_connection,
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
/// FrankenPHP's port.
fn refuse_a_member_port_conflict(
    project_name: &str,
    application: &str,
    database: Option<&ProjectDatabase>,
    cache: Option<&ProjectCache>,
    typesense: Option<&ProjectTypesense>,
    garage: Option<&ProjectGarage>,
) -> Result<()> {
    let mut bound: Vec<(&str, u16)> = vec![(application, catalog::APPLICATION_HTTP_PORT)];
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

/// The ports of the shared native services, read once per resolution and
/// only when a project addresses one of them through the Proxy local: with
/// none, an unreadable service row cannot affect the resolution.
async fn shared_service_ports<'a>(
    pool: &SqlitePool,
    cached: &'a mut Option<ServicePorts>,
) -> &'a ServicePorts {
    match cached {
        Some(ports) => ports,
        None => cached.insert(core_ports::fetch_service_ports(pool).await),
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
