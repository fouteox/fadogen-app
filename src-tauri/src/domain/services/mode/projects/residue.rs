use super::*;

/// The blind, identity-driven half of the orphan sweep: every pending
/// deletion tombstone whose slug no living project claims has every file
/// name the catalog can have emitted for its identity stopped and removed
/// remotely, host homonyms and marker included, then the tombstone is
/// consumed. A tombstone for a living identity remains pending until deletion commits.
pub(super) async fn remove_tombstoned_residue(
    podman: &impl crate::infra::podman::PodmanPort,
    pool: &SqlitePool,
    reference_dir: &Path,
) -> Result<bool> {
    let tombstones = deletion_tombstones(reference_dir)?;
    if tombstones.is_empty() {
        return Ok(false);
    }
    let living = living_identities(pool).await?;
    let mut removed = false;
    for (slug, tombstone_key) in &tombstones {
        // A reused hostname: the tombstone still names the OLD identity's
        // residue. With the living project's own pod copy deposited, the
        // homonymous remote files are the living project's, only the old
        // identity's volumes remain removable by name; with no such copy,
        // any homonymous remote residue is the old project's, removed
        // whole (review of PR #63). A tombstone matching the living
        // identity names nothing foreign and is simply dropped.
        let names = match living.get(slug) {
            Some(living_key) if living_key == tombstone_key => {
                // The identity still lives: this tombstone was written by
                // a deletion that has not committed yet, the write
                // precedes the row removal, and deletions do not hold the
                // mode switch lock, or by one that failed right after.
                // Erased here, a rollout resolved before the row vanished
                // could still deposit the project, fail past its remote
                // writes, and leave residue with no row, copy or tombstone
                // to discover it. Left in place: it names nothing foreign
                // and triggers nothing while the identity lives, and the
                // committed deletion's own sweep consumes it (review of
                // PR #63).
                continue;
            }
            Some(living_key) => {
                if desired_state(reference_dir, slug, living_key)?.is_some() {
                    catalog::project_unit_file_names(slug, tombstone_key)
                        .into_iter()
                        .filter(|name| name.ends_with(".volume"))
                        .collect::<Vec<_>>()
                } else {
                    catalog::project_unit_file_names(slug, tombstone_key)
                }
            }
            None => catalog::project_unit_file_names(slug, tombstone_key),
        };
        blind_remove_identity(podman, reference_dir, slug, &names).await?;
        clear_deletion_tombstone_key(reference_dir, slug, tombstone_key)?;
        removed = true;
    }
    Ok(removed)
}

/// Blindly stops and removes the given catalog-shaped file `names` of
/// `slug`, remotely and in the host reference dir: the identity-derived
/// removal for residue no host file can name, a deleted project's
/// tombstone, or a degraded switch-off whose reference copy never landed
/// (review of PR #63). The pod service is stopped only when the whole
/// family goes (the `.pod` name is present): a volumes-only pass must not
/// stop, nor unmark, a living project's homonymous pod.
pub(crate) async fn blind_remove_identity(
    podman: &impl crate::infra::podman::PodmanPort,
    reference_dir: &Path,
    slug: &str,
    names: &[String],
) -> Result<()> {
    let stop_pod = names.iter().any(|name| name.ends_with(".pod"));
    if stop_pod {
        let pod_service = format!("fadogen-{slug}-pod.service");
        match podman.systemctl_user(&["stop", &pod_service]).await {
            Ok(output) if output.success() || output.code == Some(5) => {}
            Ok(output) => {
                return Err(ServiceError::MachineUnavailable(format!(
                    "`systemctl --user stop` failed: {}",
                    output.stderr.trim()
                )));
            }
            Err(e) => return Err(crate::domain::services::mode::machine::unavailable(e)),
        }
    }
    let targets: Vec<String> = names
        .iter()
        .map(|name| crate::domain::services::mode::units::quadlet_target(podman.channel(), name))
        .collect();
    let mut command = vec!["rm", "-f"];
    command.extend(targets.iter().map(String::as_str));
    match podman.ssh(&command, None).await {
        Ok(output) if output.success() => {}
        Ok(output) => {
            return Err(ServiceError::MachineUnavailable(format!(
                "`rm` failed: {}",
                output.stderr.trim()
            )));
        }
        Err(e) => return Err(crate::domain::services::mode::machine::unavailable(e)),
    }
    crate::domain::services::mode::units::daemon_reload(podman).await?;
    for name in names {
        match std::fs::remove_file(reference_dir.join(name)) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    if stop_pod {
        clear_applied_marker(reference_dir, slug)?;
        crate::domain::services::mode::markers::clear_stop_pending(reference_dir, slug).map_err(
            |e| {
                ServiceError::InitFailed(format!(
                    "the stop-pending token of {slug} could not be removed: {e}"
                ))
            },
        )?;
    }
    Ok(())
}
