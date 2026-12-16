//! The durable witness of the volume a project's data was copied into
//! (ADR 0025).
//!
//! A copy into a member lands in a volume of the Machine, and nothing on
//! the host said that volume was still the one the data reached: a Machine
//! removed and recreated hands the pod fresh empty volumes, the project
//! still reads as a container project, and the return to the Native mode
//! then carried an empty member over the native data (issue #360). The
//! witness is what remembers: one file per member, written just before its
//! copy, holding the creation date Podman gives the volume. A volume
//! whose date changed, or that is gone, was never filled: its member is
//! owed its data again, which the copy-due token says, so the return keeps
//! the native data and the next entry copies it into the new volume.
//!
//! The witnesses live in a directory of their own under the reference
//! directory, named like the copy-due tokens, and are synced to disk like
//! them.

use super::copy_files::{CopyFiles, remove};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::domain::services::error::{Result, ServiceError};
use crate::domain::services::mode::copy_due::{self, CopyMember};
use crate::domain::services::mode::machine;
use crate::infra::podman::PodmanPort;
use crate::shared::shell::Script;

const EXTENSION: &str = "copy-witness";

/// What a witness stands for: the member, its volume, and the creation date
/// the volume had when the copy landed.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Witness {
    path: PathBuf,
    member: CopyMember,
    volume: String,
    created: String,
}

fn files(reference_dir: &Path) -> CopyFiles {
    CopyFiles::new(reference_dir, EXTENSION)
}

/// The witnesses of one project, with what each one holds.
fn witnesses_of(
    reference_dir: &Path,
    slug: &str,
    volume_key: &str,
) -> std::io::Result<Vec<Witness>> {
    files(reference_dir)
        .of_project(slug, volume_key)?
        .into_iter()
        .map(|record| {
            let created = std::fs::read_to_string(&record.path)?.trim().to_string();
            Ok(Witness {
                path: record.path,
                member: record.member,
                volume: record.volume,
                created,
            })
        })
        .collect()
}

/// Writes the witness of one member, replacing whatever this project's
/// member was witnessed in before: a member whose engine changed lives in
/// another volume, and only the last copy says where the data is.
fn write(
    reference_dir: &Path,
    slug: &str,
    volume_key: &str,
    member: CopyMember,
    volume: &str,
    created: &str,
) -> std::io::Result<()> {
    let files = files(reference_dir);
    files.write(volume, member, created.as_bytes())?;
    let records = files.of_project(slug, volume_key)?;
    files.remove_all(
        records
            .into_iter()
            .filter(|r| r.member == member && r.volume != volume)
            .map(|r| r.path),
    )?;
    Ok(())
}

/// Reads the creation date of each of `volumes` where the Engine lives,
/// `None` for a volume that does not exist. One round trip. Any other
/// failure is an error: a date that cannot be read says nothing about the
/// volume, and collapsing it into "gone" or "same" would decide for it.
async fn creation_dates(
    podman: &impl PodmanPort,
    volumes: &[&str],
) -> Result<HashMap<String, Option<String>>> {
    let mut script = Script::new();
    for volume in volumes {
        script.arg(volume)?;
    }
    script.line(
        r#"for v in "$@"; do
  podman volume exists "$v"; rc=$?
  if [ "$rc" -eq 0 ]; then
    printf '%s ' "$v"
    podman volume inspect --format '{{.CreatedAt}}' "$v" || exit 1
  elif [ "$rc" -eq 1 ]; then
    printf '%s -\n' "$v"
  else
    exit "$rc"
  fi
done"#,
    );
    let output = podman
        .run_script(&script)
        .await
        .map_err(machine::unavailable)?;
    if !output.success() {
        return Err(ServiceError::MachineUnavailable(format!(
            "the data volumes could not be inspected: {}",
            output.stderr.trim()
        )));
    }
    let mut dates = HashMap::new();
    for line in output.stdout.lines() {
        if let Some((volume, created)) = line.trim().split_once(' ') {
            let created = created.trim();
            dates.insert(
                volume.to_string(),
                (created != "-").then(|| created.to_string()),
            );
        }
    }
    // A volume the answer does not name was not read.
    match volumes.iter().find(|volume| !dates.contains_key(**volume)) {
        Some(volume) => Err(ServiceError::MachineUnavailable(format!(
            "the creation date of the volume {volume} could not be read"
        ))),
        None => Ok(dates),
    }
}

/// Witnesses the volumes the copies of `landed` are about to land in, each
/// member with its volume, after reading the date Podman created each
/// volume at.
pub async fn record(
    podman: &impl PodmanPort,
    reference_dir: &Path,
    slug: &str,
    volume_key: &str,
    landed: &[(CopyMember, String)],
) -> Result<()> {
    if landed.is_empty() {
        return Ok(());
    }
    let volumes: Vec<&str> = landed.iter().map(|(_, volume)| volume.as_str()).collect();
    let dates = creation_dates(podman, &volumes).await?;
    for (member, volume) in landed {
        let Some(Some(created)) = dates.get(volume) else {
            return Err(ServiceError::InitFailed(format!(
                "the copy of {slug} cannot land in the volume {volume}, which does not exist"
            )));
        };
        write(reference_dir, slug, volume_key, *member, volume, created).map_err(|e| {
            ServiceError::InitFailed(format!(
                "the copy witness of {slug} could not be written: {e}"
            ))
        })?;
    }
    Ok(())
}

/// Marks as owed its data again every member of this project whose
/// witnessed volume was recreated or is gone, and drops its witness.
/// Answers whether any member was marked. Asks Podman nothing when no
/// copy of the project was ever witnessed.
pub async fn mark_lost_copies(
    podman: &impl PodmanPort,
    reference_dir: &Path,
    slug: &str,
    volume_key: &str,
) -> Result<bool> {
    let unreadable = |e: std::io::Error| {
        ServiceError::InitFailed(format!(
            "the copy witnesses of {slug} could not be read: {e}"
        ))
    };
    let witnesses = witnesses_of(reference_dir, slug, volume_key).map_err(unreadable)?;
    if witnesses.is_empty() {
        return Ok(false);
    }
    let volumes: Vec<&str> = witnesses.iter().map(|w| w.volume.as_str()).collect();
    let dates = creation_dates(podman, &volumes).await?;
    let mut marked = false;
    for witness in &witnesses {
        let now = dates.get(&witness.volume).cloned().flatten();
        if now.as_deref() == Some(witness.created.as_str()) {
            continue;
        }
        log::warn!(
            "[Mode] The {:?} volume of {slug} is not the one its data was copied into, created at {} then and {} now: the member is owed its data again",
            witness.member,
            witness.created,
            now.as_deref().unwrap_or("gone"),
        );
        // The token first: a witness dropped before it would leave nothing
        // that says the volume was lost.
        copy_due::mark(reference_dir, &witness.volume, witness.member).map_err(|e| {
            ServiceError::CopyDueTokenNotWritten {
                name: slug.to_string(),
                detail: e.to_string(),
            }
        })?;
        remove(&witness.path).map_err(unreadable)?;
        marked = true;
    }
    if marked {
        files(reference_dir).sync().map_err(unreadable)?;
    }
    Ok(marked)
}

/// Drops the witnesses of a project that is native again: its members'
/// data has come back, and the next entry witnesses its own copies.
pub fn forget(reference_dir: &Path, slug: &str, volume_key: &str) -> std::io::Result<()> {
    let files = files(reference_dir);
    let records = files.of_project(slug, volume_key)?;
    files.remove_all(records.into_iter().map(|r| r.path))?;
    Ok(())
}

/// Removes the witnesses no living project claims, `living` mapping each
/// living slug to its volume key. Answers whether anything was removed.
pub fn remove_orphans(
    reference_dir: &Path,
    living: &HashMap<String, String>,
) -> std::io::Result<bool> {
    files(reference_dir).remove_orphans(living)
}

#[cfg(test)]
mod tests;
