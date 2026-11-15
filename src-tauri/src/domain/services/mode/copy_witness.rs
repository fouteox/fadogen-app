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

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::domain::services::error::{Result, ServiceError};
use crate::domain::services::mode::copy_due::{self, CopyMember};
use crate::domain::services::mode::machine;
use crate::infra::podman::PodmanPort;
use crate::shared::shell::Script;

/// The directory of the witnesses, under the reference directory.
const DIRECTORY: &str = ".copy-witness";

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

fn directory(reference_dir: &Path) -> PathBuf {
    reference_dir.join(DIRECTORY)
}

fn sync_directory(reference_dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    std::fs::File::open(directory(reference_dir))?.sync_all()?;
    #[cfg(not(unix))]
    let _ = reference_dir;
    Ok(())
}

/// The witnesses of one project, with what each one holds.
fn witnesses_of(
    reference_dir: &Path,
    slug: &str,
    volume_key: &str,
) -> std::io::Result<Vec<Witness>> {
    let entries = match std::fs::read_dir(directory(reference_dir)) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut witnesses = Vec::new();
    for entry in entries {
        let entry = entry?;
        let file_name = entry.file_name();
        let Some((volume, member)) = file_name
            .to_str()
            .and_then(|name| copy_due::volume_and_member(slug, volume_key, name, EXTENSION))
        else {
            continue;
        };
        witnesses.push(Witness {
            path: entry.path(),
            member,
            volume: volume.to_string(),
            created: std::fs::read_to_string(entry.path())?.trim().to_string(),
        });
    }
    Ok(witnesses)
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
    let directory = directory(reference_dir);
    std::fs::create_dir_all(&directory)?;
    let mut file = tempfile::NamedTempFile::new_in(&directory)?;
    file.write_all(created.as_bytes())?;
    file.as_file().sync_all()?;
    let name = format!("{volume}.{}.{EXTENSION}", member.in_token_name());
    file.persist(directory.join(&name)).map_err(|e| e.error)?;
    for stale in witnesses_of(reference_dir, slug, volume_key)? {
        if stale.member == member && stale.volume != volume {
            remove(&stale.path)?;
        }
    }
    sync_directory(reference_dir)
}

fn remove(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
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
        sync_directory(reference_dir).map_err(unreadable)?;
    }
    Ok(marked)
}

/// Drops the witnesses of a project that is native again: its members'
/// data has come back, and the next entry witnesses its own copies.
pub fn forget(reference_dir: &Path, slug: &str, volume_key: &str) -> std::io::Result<()> {
    let witnesses = witnesses_of(reference_dir, slug, volume_key)?;
    for witness in &witnesses {
        remove(&witness.path)?;
    }
    if !witnesses.is_empty() {
        sync_directory(reference_dir)?;
    }
    Ok(())
}

/// Removes the witnesses no living project claims, `living` mapping each
/// living slug to its volume key. Answers whether anything was removed.
pub fn remove_orphans(
    reference_dir: &Path,
    living: &HashMap<String, String>,
) -> std::io::Result<bool> {
    let entries = match std::fs::read_dir(directory(reference_dir)) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    let mut removed = false;
    for entry in entries {
        let entry = entry?;
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        // A file this module never wrote is not its to remove.
        if !name.ends_with(&format!(".{EXTENSION}"))
            || living.iter().any(|(slug, key)| {
                copy_due::volume_and_member(slug, key, name, EXTENSION).is_some()
            })
        {
            continue;
        }
        remove(&entry.path())?;
        removed = true;
    }
    if removed {
        sync_directory(reference_dir)?;
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infra::podman::CommandOutput;
    use crate::infra::podman::fake::ScriptedPodman;

    const DATABASE: &str = "fadogen-shop-a1b2c3d4-mariadb12-data";
    const CACHE: &str = "fadogen-shop-a1b2c3d4-redis8-data";
    const FIRST: &str = "2026-11-15 17:02:11.120934 +0000 UTC";
    const SECOND: &str = "2026-11-15 18:40:52.551003 +0000 UTC";

    fn answer(stdout: &str) -> CommandOutput {
        CommandOutput {
            code: Some(0),
            stdout: stdout.to_string(),
            stderr: String::new(),
        }
    }

    async fn witnessed(dir: &Path) -> ScriptedPodman {
        let podman = ScriptedPodman::new()
            .ssh_output(answer(&format!("{DATABASE} {FIRST}\n{CACHE} {FIRST}\n")));
        record(
            &podman,
            dir,
            "shop",
            "a1b2c3d4",
            &[
                (CopyMember::Database, DATABASE.to_string()),
                (CopyMember::Cache, CACHE.to_string()),
            ],
        )
        .await
        .unwrap();
        podman
    }

    #[tokio::test]
    async fn the_volumes_of_a_copy_are_read_in_one_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let podman = witnessed(dir.path()).await;

        let calls = podman.calls();
        assert_eq!(calls.len(), 1);
        let script = calls[0].script().unwrap();
        assert!(
            script.contains(&format!("set -- '{DATABASE}' '{CACHE}'")),
            "{script}"
        );
        assert!(script.contains("podman volume inspect --format '{{.CreatedAt}}'"));
    }

    #[tokio::test]
    async fn the_same_volumes_owe_nothing() {
        let dir = tempfile::tempdir().unwrap();
        witnessed(dir.path()).await;
        let podman = ScriptedPodman::new()
            .ssh_output(answer(&format!("{DATABASE} {FIRST}\n{CACHE} {FIRST}\n")));

        assert!(
            !mark_lost_copies(&podman, dir.path(), "shop", "a1b2c3d4")
                .await
                .unwrap()
        );
        assert_eq!(
            copy_due::of_project(dir.path(), "shop", "a1b2c3d4").unwrap(),
            copy_due::CopyDue::default()
        );
    }

    #[tokio::test]
    async fn a_recreated_or_vanished_volume_owes_its_member_the_data_again() {
        // The Machine removed and recreated: the database volume exists
        // under a new date, the cache volume is not created yet.
        let dir = tempfile::tempdir().unwrap();
        witnessed(dir.path()).await;
        let podman =
            ScriptedPodman::new().ssh_output(answer(&format!("{DATABASE} {SECOND}\n{CACHE} -\n")));

        assert!(
            mark_lost_copies(&podman, dir.path(), "shop", "a1b2c3d4")
                .await
                .unwrap()
        );

        assert_eq!(
            copy_due::of_project(dir.path(), "shop", "a1b2c3d4").unwrap(),
            copy_due::CopyDue {
                database: true,
                cache: true
            }
        );
        // The witnesses are spent: the next check asks Podman nothing.
        let silent = ScriptedPodman::new();
        assert!(
            !mark_lost_copies(&silent, dir.path(), "shop", "a1b2c3d4")
                .await
                .unwrap()
        );
        assert!(silent.calls().is_empty());
    }

    #[tokio::test]
    async fn an_unreadable_volume_is_an_error_and_marks_nothing() {
        let dir = tempfile::tempdir().unwrap();
        witnessed(dir.path()).await;
        let podman = ScriptedPodman::new().ssh_output(CommandOutput {
            code: Some(125),
            stdout: String::new(),
            stderr: "Error: database is locked".into(),
        });

        assert!(
            mark_lost_copies(&podman, dir.path(), "shop", "a1b2c3d4")
                .await
                .is_err()
        );
        assert_eq!(
            copy_due::of_project(dir.path(), "shop", "a1b2c3d4").unwrap(),
            copy_due::CopyDue::default()
        );

        // An answer that leaves a volume out is no better.
        let partial = ScriptedPodman::new().ssh_output(answer(&format!("{DATABASE} {FIRST}\n")));
        assert!(
            mark_lost_copies(&partial, dir.path(), "shop", "a1b2c3d4")
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn a_new_copy_replaces_the_witness_of_another_engine() {
        let dir = tempfile::tempdir().unwrap();
        witnessed(dir.path()).await;
        let mysql = "fadogen-shop-a1b2c3d4-mysql8-data";
        let podman = ScriptedPodman::new().ssh_output(answer(&format!("{mysql} {SECOND}\n")));
        record(
            &podman,
            dir.path(),
            "shop",
            "a1b2c3d4",
            &[(CopyMember::Database, mysql.to_string())],
        )
        .await
        .unwrap();

        let mut volumes: Vec<String> = witnesses_of(dir.path(), "shop", "a1b2c3d4")
            .unwrap()
            .into_iter()
            .map(|w| w.volume)
            .collect();
        volumes.sort();
        assert_eq!(volumes, [mysql, CACHE]);
    }

    #[tokio::test]
    async fn forget_and_the_orphan_sweep_leave_other_projects_alone() {
        let dir = tempfile::tempdir().unwrap();
        witnessed(dir.path()).await;
        let other = "fadogen-gone-e5f6a7b8-redis8-data";
        write(
            dir.path(),
            "gone",
            "e5f6a7b8",
            CopyMember::Cache,
            other,
            FIRST,
        )
        .unwrap();
        let living = HashMap::from([("shop".to_string(), "a1b2c3d4".to_string())]);

        assert!(remove_orphans(dir.path(), &living).unwrap());
        assert!(
            witnesses_of(dir.path(), "gone", "e5f6a7b8")
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            witnesses_of(dir.path(), "shop", "a1b2c3d4").unwrap().len(),
            2
        );

        forget(dir.path(), "shop", "a1b2c3d4").unwrap();
        assert!(
            witnesses_of(dir.path(), "shop", "a1b2c3d4")
                .unwrap()
                .is_empty()
        );
    }
}
