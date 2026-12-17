use super::*;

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
        .filter(|slug| catalog::valid_project_slug(slug))
        .ok_or_else(|| {
            ServiceError::InvalidInput(format!(
                "project {} has an unusable local URL: {}",
                project.name, project.local_url
            ))
        })?;
    Ok(slug.to_string())
}

/// The identity a deposited pod rendering records, from its leading
/// `# FadogenProject=` line (emitted by the pod renderer).
pub(super) fn recorded_identity(content: &str) -> Option<&str> {
    content
        .lines()
        .find_map(|line| line.strip_prefix("# FadogenProject="))
}

/// Whether catalog-shaped files of `slug`'s family exist in the reference
/// dir with NO identity-bearing `.pod` copy beside them: member or volume
/// copies left by a failed partial deposit cannot prove their owner, a
/// deleted project's residue under a reused hostname would otherwise be
/// preserved by the sweep and adopted by the next deposit (review of
/// PR #63). Reclaimed conservatively: a living project's own partial
/// residue is redeposited whole by its next rollout anyway.
pub(super) fn identityless_family(reference_dir: &Path, slug: &str) -> Result<bool> {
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
pub(super) fn desired_state(
    reference_dir: &Path,
    slug: &str,
    volume_key: &str,
) -> Result<Option<bool>> {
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

pub(super) fn project_key(project: &Project) -> Result<String> {
    volume_key(&project.id).ok_or_else(|| {
        ServiceError::InvalidInput(format!(
            "project {} has an unusable id: {}",
            project.name, project.id
        ))
    })
}

pub(in crate::domain::services::mode) fn required_key(project_id: &str) -> Result<String> {
    volume_key(project_id).ok_or_else(|| {
        ServiceError::InvalidInput(format!("project {project_id} has an unusable id"))
    })
}

pub(in crate::domain::services::mode) async fn load_project(
    pool: &SqlitePool,
    project_id: &str,
) -> Result<Project> {
    SqliteProjectRepository::new(pool.clone())
        .get_by_id(project_id)
        .await
        .map_err(|e| ServiceError::InvalidInput(e.to_string()))
}

pub(super) async fn living_identities(
    pool: &SqlitePool,
) -> Result<std::collections::HashMap<String, String>> {
    let projects = SqliteProjectRepository::new(pool.clone())
        .get_all()
        .await
        .map_err(|e| ServiceError::InvalidInput(e.to_string()))?;
    projects
        .iter()
        .map(|project| Ok((slug_from_local_url(project)?, project_key(project)?)))
        .collect()
}
