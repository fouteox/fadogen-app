use super::*;

/// The living slugs whose deposited `.pod` still records ANOTHER identity:
/// a deleted project's ghost holding a reused slug. After a FAILED orphan
/// removal, the switch must neither redeposit nor drive these slugs, the
/// new rendering would take over the ghost's identity file while the ghost
/// pod may still run, and later sweeps could then never stop it (review of
/// PR #63). An unreadable copy blocks the slug until ownership can be established.
pub async fn ghost_held_living_slugs(
    pool: &SqlitePool,
    reference_dir: &Path,
) -> Result<std::collections::HashSet<String>> {
    let repo = SqliteProjectRepository::new(pool.clone());
    let projects = repo
        .get_all()
        .await
        .map_err(|e| ServiceError::InvalidInput(e.to_string()))?;
    let mut ghost_held = std::collections::HashSet::new();
    for project in &projects {
        let slug = slug_from_local_url(project)?;
        let key = project_key(project)?;
        let path = reference_dir.join(catalog::project_pod_file_name(&slug));
        match std::fs::read_to_string(&path) {
            Ok(content) => {
                if recorded_identity(&content) != Some(key.as_str()) {
                    ghost_held.insert(slug);
                }
            }
            // No pod copy: an identity-less family is held conservatively,
            // exactly like the sweep classifies it, and so is a slug
            // whose deletion tombstone names ANOTHER identity: the old
            // project's residue may exist only remotely, invisible to
            // every host-file check, and depositing over it before the
            // sweep consumed the tombstone would adopt it (review of
            // PR #63).
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if identityless_family(reference_dir, &slug)?
                    || has_differing_tombstone(reference_dir, &slug, &key)
                {
                    ghost_held.insert(slug);
                }
            }
            // Unreadable: held conservatively, a gesture must not deposit
            // over a copy whose identity cannot be established (review of
            // PR #63).
            Err(_) => {
                ghost_held.insert(slug);
            }
        }
    }
    Ok(ghost_held)
}

/// Removes the deposited Units of every project no longer in the database:
/// stop, rm, daemon-reload through [`crate::domain::services::mode::units::remove_units`] (reference
/// copies included), then the host-side applied markers. Living slugs come
/// from the whole database, a project whose tree is missing is skipped by
/// the resolution but NOT deleted, and its Units must survive. A project
/// row whose local URL is unusable aborts the removal instead: guessing its
/// slug wrong could tear down a living project's pod.
///
/// Returns whether anything was removed: the caller must then supersede any
/// in-flight startup snapshot, which may still hold the deleted project
/// resolved and would redeposit it (review of PR #63).

pub async fn remove_orphan_project_units(
    podman: &impl crate::infra::podman::PodmanPort,
    pool: &SqlitePool,
    reference_dir: &Path,
) -> Result<bool> {
    let living = living_identities(pool).await?;
    let orphans = orphan_project_units(reference_dir, &living)?;
    if !orphans.units.is_empty() {
        crate::domain::services::mode::units::remove_units(podman, &orphans.units, reference_dir)
            .await?;
    }
    for marker in &orphans.markers {
        match std::fs::remove_file(marker) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    // A deleted project's copy-due tokens go with it: nothing else would
    // ever consume them (ADR 0025).
    let tokens = crate::domain::services::mode::copy_due::remove_orphans(reference_dir, &living)?
        // Likewise the tokens of the members its pod was owed.
        | member_owed::remove_orphans(reference_dir, &living)?
        // And the witnesses of its copies.
        | crate::domain::services::mode::copy_witness::remove_orphans(reference_dir, &living)?;
    // The blind half runs after the host-driven scan: pending deletion
    // tombstones name residue the host files cannot (review of PR #63).
    let tombstoned = remove_tombstoned_residue(podman, pool, reference_dir).await?;
    Ok(!orphans.units.is_empty() || !orphans.markers.is_empty() || tokens || tombstoned)
}
