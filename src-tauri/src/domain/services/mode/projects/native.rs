use super::*;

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
    let project = load_project(pool, project_id).await?;
    let slug = slug_from_local_url(&project)?;
    let volume_key = required_key(project_id)?;
    Ok(ProjectNativeInputs {
        project_path: PathBuf::from(&project.path),
        project_id: project_id.to_string(),
        copy_due: crate::domain::services::mode::copy_due::of_project(
            reference_dir,
            &slug,
            &volume_key,
        )?,
        volume_key,
        slug: slug.clone(),
        derived: project_services(&project)?,
        php_version: if project.server.is_compiled() {
            VERSION_DEFAULT.into()
        } else {
            project.php_version
        },
        installed: datastore_repo::get_all_services(pool)
            .await
            .map_err(|e| ServiceError::InvalidInput(e.to_string()))?,
        deposited_database: deposited_database_member(reference_dir, &slug)?,
        deposited_cache: deposited_cache_member(reference_dir, &slug)?,
        neighbours: neighbour_databases(pool, project_id).await?,
    })
}

/// The databases every other native project's `.env` names. A project whose
/// tree or `.env` cannot be read names none: it is not serving anything.
async fn neighbour_databases(
    pool: &SqlitePool,
    project_id: &str,
) -> Result<Vec<NeighbourDatabase>> {
    let projects = SqliteProjectRepository::new(pool.clone())
        .get_all()
        .await
        .map_err(|e| ServiceError::InvalidInput(e.to_string()))?;
    Ok(projects
        .into_iter()
        .filter(|project| project.id != project_id && project.mode == DevMode::Native)
        .filter_map(|project| {
            let database = project_services(&project)
                .inspect_err(|e| {
                    log::warn!("[Mode] Database of {} not read: {e}", project.name);
                })
                .ok()?
                .database?;
            Some(NeighbourDatabase {
                project: project.name,
                engine: database.engine,
                port: database.port,
                database: database.database,
            })
        })
        .collect())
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
    let key = required_key(project_id)?;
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
    let project = load_project(pool, project_id).await?;
    let slug = slug_from_local_url(&project)?;
    let key = required_key(project_id)?;
    let derived = project_services(&project)?;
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
