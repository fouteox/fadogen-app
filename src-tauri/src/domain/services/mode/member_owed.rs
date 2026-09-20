//! The durable token saying a project's pod is owed a shared member,
//! Typesense or Garage (ADR 0025).
//!
//! A Container-mode creation that reads a platform with no native build of
//! the service plans on the pod carrying it: it installs no native
//! singleton and creates no native bucket. The birth gesture is handed that
//! answer, but a birth that fails before its first deposit is replayed by
//! the launch pass, which never asks the network and resolves under "all
//! served": with no member copy deposited yet, nothing would say the pod
//! was to carry the member. The token is what remembers, one file per
//! member, written by the birth gesture before anything else. The
//! resolution reads a member as decided when its copy is deposited or its
//! token stands.
//!
//! The tokens live in a directory of their own under the reference
//! directory, named after the project's identity, slug and volume key, so a
//! later project reusing the slug never inherits one, and are synced to
//! disk like the copy-due tokens.

use std::io::Write;
use std::path::{Path, PathBuf};

/// The directory of the tokens, under the reference directory. A directory,
/// so no scan of the reference copies ever reads a token as a Unit file.
const DIRECTORY: &str = ".member-owed";

const EXTENSION: &str = "member-owed";

/// The two shared services a pod may carry as members.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SharedMember {
    Typesense,
    Garage,
}

impl SharedMember {
    const ALL: [Self; 2] = [Self::Typesense, Self::Garage];

    fn in_token_name(self) -> &'static str {
        match self {
            Self::Typesense => "typesense",
            Self::Garage => "garage",
        }
    }
}

fn directory(reference_dir: &Path) -> PathBuf {
    reference_dir.join(DIRECTORY)
}

fn token_name(slug: &str, volume_key: &str, member: SharedMember) -> String {
    format!(
        "fadogen-{slug}-{volume_key}.{}.{EXTENSION}",
        member.in_token_name()
    )
}

/// Writes the token of one member. Synced, file and directory: the gesture
/// that follows must never outlive it.
pub fn mark(
    reference_dir: &Path,
    slug: &str,
    volume_key: &str,
    member: SharedMember,
) -> std::io::Result<()> {
    let directory = directory(reference_dir);
    std::fs::create_dir_all(&directory)?;
    let mut file = tempfile::NamedTempFile::new_in(&directory)?;
    file.write_all(b"#")?;
    file.as_file().sync_all()?;
    file.persist(directory.join(token_name(slug, volume_key, member)))
        .map_err(|e| e.error)?;
    #[cfg(unix)]
    std::fs::File::open(&directory)?.sync_all()?;
    Ok(())
}

/// Whether this project's pod is owed `member`. An indeterminate read is an
/// error, never "not owed": collapsing it would drop the member from a pod
/// on a platform with no native service to fall back on.
pub fn is_owed(
    reference_dir: &Path,
    slug: &str,
    volume_key: &str,
    member: SharedMember,
) -> std::io::Result<bool> {
    directory(reference_dir)
        .join(token_name(slug, volume_key, member))
        .try_exists()
}

/// Consumes the token of one member: its copy is deposited and decides
/// from now on, or the `.env` stopped using the service.
pub fn clear(
    reference_dir: &Path,
    slug: &str,
    volume_key: &str,
    member: SharedMember,
) -> std::io::Result<()> {
    match std::fs::remove_file(directory(reference_dir).join(token_name(slug, volume_key, member)))
    {
        Ok(()) => {
            #[cfg(unix)]
            std::fs::File::open(directory(reference_dir))?.sync_all()?;
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Removes the tokens no living project claims, `living` mapping each
/// living slug to its volume key. Answers whether anything was removed.
pub fn remove_orphans(
    reference_dir: &Path,
    living: &std::collections::HashMap<String, String>,
) -> std::io::Result<bool> {
    let entries = match std::fs::read_dir(directory(reference_dir)) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    let claimed: std::collections::HashSet<String> = living
        .iter()
        .flat_map(|(slug, key)| {
            SharedMember::ALL
                .into_iter()
                .map(move |member| token_name(slug, key, member))
        })
        .collect();
    let mut removed = false;
    for entry in entries {
        let entry = entry?;
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        // A file this module never wrote is not its to remove.
        if !name.ends_with(&format!(".{EXTENSION}")) || claimed.contains(name) {
            continue;
        }
        match std::fs::remove_file(entry.path()) {
            Ok(()) => removed = true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    #[cfg(unix)]
    if removed {
        std::fs::File::open(directory(reference_dir))?.sync_all()?;
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_stands_for_its_project_and_its_member_alone() {
        let dir = tempfile::tempdir().unwrap();
        mark(dir.path(), "shop", "a1b2c3d4", SharedMember::Garage).unwrap();

        assert!(is_owed(dir.path(), "shop", "a1b2c3d4", SharedMember::Garage).unwrap());
        assert!(!is_owed(dir.path(), "shop", "a1b2c3d4", SharedMember::Typesense).unwrap());
        // A later project reusing the slug has another identity.
        assert!(!is_owed(dir.path(), "shop", "ffff0000", SharedMember::Garage).unwrap());
        assert!(!is_owed(dir.path(), "shop-two", "a1b2c3d4", SharedMember::Garage).unwrap());
    }

    #[test]
    fn a_cleared_token_is_gone_and_clearing_twice_is_quiet() {
        let dir = tempfile::tempdir().unwrap();
        mark(dir.path(), "shop", "a1b2c3d4", SharedMember::Typesense).unwrap();
        clear(dir.path(), "shop", "a1b2c3d4", SharedMember::Typesense).unwrap();
        assert!(!is_owed(dir.path(), "shop", "a1b2c3d4", SharedMember::Typesense).unwrap());
        clear(dir.path(), "shop", "a1b2c3d4", SharedMember::Typesense).unwrap();
        // Nor does a directory that never existed read as an error.
        let empty = tempfile::tempdir().unwrap();
        assert!(!is_owed(empty.path(), "shop", "a1b2c3d4", SharedMember::Garage).unwrap());
        clear(empty.path(), "shop", "a1b2c3d4", SharedMember::Garage).unwrap();
    }

    #[test]
    fn the_orphan_sweep_keeps_the_tokens_of_the_living_projects() {
        let dir = tempfile::tempdir().unwrap();
        mark(dir.path(), "living", "a1b2c3d4", SharedMember::Garage).unwrap();
        mark(dir.path(), "deleted", "ffff0000", SharedMember::Garage).unwrap();
        // The slug lives on under another identity: the old token is an orphan.
        mark(dir.path(), "living", "00001111", SharedMember::Typesense).unwrap();
        let foreign = directory(dir.path()).join("notes.txt");
        std::fs::write(&foreign, "mine").unwrap();
        let living =
            std::collections::HashMap::from([("living".to_string(), "a1b2c3d4".to_string())]);

        assert!(remove_orphans(dir.path(), &living).unwrap());

        assert!(is_owed(dir.path(), "living", "a1b2c3d4", SharedMember::Garage).unwrap());
        assert!(!is_owed(dir.path(), "deleted", "ffff0000", SharedMember::Garage).unwrap());
        assert!(!is_owed(dir.path(), "living", "00001111", SharedMember::Typesense).unwrap());
        assert!(foreign.exists(), "a file this module never wrote stays");
        assert!(!remove_orphans(dir.path(), &living).unwrap());
    }
}
