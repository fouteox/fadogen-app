use super::*;

pub async fn compiled_server_ready(
    podman: &impl crate::infra::podman::PodmanPort,
    project: &Project,
) -> Result<Option<bool>> {
    use crate::shared::shell::shell_quote;
    let slug = slug_from_local_url(project)?;
    let Some(container) = catalog::compiled_container_name(&slug, project.server) else {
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
    let project = load_project(pool, project_id).await?;
    let slug = slug_from_local_url(&project)?;
    let identity = project_key(&project)?;
    let copy_due =
        crate::domain::services::mode::copy_due::of_project(reference_dir, &slug, &identity)?;
    let Some(switched_on) = desired_state(reference_dir, &slug, &identity)? else {
        return Ok(None);
    };
    Ok(Some(ProjectPodState {
        switched_on,
        identity,
        copy_due,
        application_ready: None,
        carries_schema_dump: !project.server.is_compiled() && carries_schema_dump(&project),
    }))
}

/// Whether the project's `.env` names a Laravel connection whose SQL dump
/// its tree carries, which the load reads the same way. An unreadable
/// `.env` only costs the page its note.
fn carries_schema_dump(project: &Project) -> bool {
    let path = Path::new(&project.path);
    match derive_services_from_env(path, &project.name) {
        Ok(derived) => derived
            .database
            .and_then(|database| database.schema_connection)
            .is_some_and(|connection| {
                matches!(
                    crate::domain::services::mode::schema_dump::choose(path, &connection),
                    crate::domain::services::mode::schema_dump::SchemaDump::Sql(_)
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
    let project = load_project(pool, project_id).await?;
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
