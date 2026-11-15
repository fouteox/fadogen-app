//! The durable token saying a member is still owed its project's data
//! (ADR 0025).
//!
//! A project's mode is written before its pod is deposited, so a gesture
//! that fails between that write and the first backup leaves nothing that
//! says a copy is due: the next gesture reads a container project, copies
//! nothing, and the return to the Native mode then carries an empty member
//! over the native data (issue #205). The token is what remembers: one file
//! per member, written BEFORE the mode, consumed once that member's copy has
//! landed or once it is settled that nothing of it can cross.
//!
//! The tokens live in a directory of their own under the reference
//! directory, named after the member's volume like its backup is, and are
//! synced to disk like the database receipts.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::domain::units::catalog;

/// The directory of the tokens, under the reference directory. A directory,
/// so no scan of the reference copies ever reads a token as a Unit file.
const DIRECTORY: &str = ".copy-due";

const EXTENSION: &str = "copy-due";

/// The two members of a pod that carry a project's data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyMember {
    Database,
    Cache,
}

impl CopyMember {
    pub const ALL: [Self; 2] = [Self::Database, Self::Cache];

    /// How a token names its member, between the volume and the extension:
    /// a volume name alone would need the catalog's engine keys to be told
    /// apart.
    pub(super) fn in_token_name(self) -> &'static str {
        match self {
            Self::Database => "database",
            Self::Cache => "cache",
        }
    }
}

/// Which members of a project are still owed their data, as the project's
/// page reads it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CopyDue {
    pub database: bool,
    pub cache: bool,
}

impl CopyDue {
    pub fn of(self, member: CopyMember) -> bool {
        match member {
            CopyMember::Database => self.database,
            CopyMember::Cache => self.cache,
        }
    }
}

fn directory(reference_dir: &Path) -> PathBuf {
    reference_dir.join(DIRECTORY)
}

/// Writes the token of one member, named after its volume. Synced, file
/// and directory: the mode write that follows must never outlive it.
pub fn mark(reference_dir: &Path, volume: &str, member: CopyMember) -> std::io::Result<()> {
    let directory = directory(reference_dir);
    std::fs::create_dir_all(&directory)?;
    let mut file = tempfile::NamedTempFile::new_in(&directory)?;
    file.write_all(b"#")?;
    file.as_file().sync_all()?;
    file.persist(directory.join(format!("{volume}.{}.{EXTENSION}", member.in_token_name())))
        .map_err(|e| e.error)?;
    #[cfg(unix)]
    std::fs::File::open(&directory)?.sync_all()?;
    Ok(())
}

/// The member a token file of this project names, `None` for any other
/// file: another project's token, or a name this module never writes.
fn member_of_token(slug: &str, volume_key: &str, file_name: &str) -> Option<CopyMember> {
    volume_and_member(slug, volume_key, file_name, EXTENSION).map(|(_, member)| member)
}

/// The volume and the member a file of this project named
/// `<volume>.<member>.<extension>` stands for, `None` for any other file.
/// Shared with the copy witnesses, which name their files the same way.
pub(super) fn volume_and_member<'a>(
    slug: &str,
    volume_key: &str,
    file_name: &'a str,
    extension: &str,
) -> Option<(&'a str, CopyMember)> {
    let stem = file_name.strip_suffix(&format!(".{extension}"))?;
    let (volume, member) = stem.rsplit_once('.')?;
    let member = CopyMember::ALL
        .into_iter()
        .find(|candidate| candidate.in_token_name() == member)?;
    // The volume name carries the project's identity, slug and key: the
    // catalog's own predicate reads it, so a project named after another
    // one's prefix never claims its files.
    (volume.starts_with(&format!("fadogen-{slug}-{volume_key}-"))
        && catalog::file_belongs_to_project(slug, &format!("{volume}.volume")))
    .then_some((volume, member))
}

/// The token files of one project, with the member each one names.
fn tokens_of(
    reference_dir: &Path,
    slug: &str,
    volume_key: &str,
) -> std::io::Result<Vec<(PathBuf, CopyMember)>> {
    let entries = match std::fs::read_dir(directory(reference_dir)) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut tokens = Vec::new();
    for entry in entries {
        let entry = entry?;
        if let Some(member) = entry
            .file_name()
            .to_str()
            .and_then(|name| member_of_token(slug, volume_key, name))
        {
            tokens.push((entry.path(), member));
        }
    }
    Ok(tokens)
}

/// Which members of this project are still owed their data. Read by
/// member and not by volume: a token written for a member whose engine the
/// `.env` has since changed still says the project's data never crossed.
///
/// An indeterminate read is an error, never "nothing due": collapsing it
/// would let a gesture succeed on an empty member.
pub fn of_project(reference_dir: &Path, slug: &str, volume_key: &str) -> std::io::Result<CopyDue> {
    let mut due = CopyDue::default();
    for (_, member) in tokens_of(reference_dir, slug, volume_key)? {
        match member {
            CopyMember::Database => due.database = true,
            CopyMember::Cache => due.cache = true,
        }
    }
    Ok(due)
}

/// Consumes the tokens of one member of this project.
pub fn clear(
    reference_dir: &Path,
    slug: &str,
    volume_key: &str,
    member: CopyMember,
) -> std::io::Result<()> {
    let mut removed = false;
    for (path, named) in tokens_of(reference_dir, slug, volume_key)? {
        if named != member {
            continue;
        }
        match std::fs::remove_file(&path) {
            Ok(()) => removed = true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    if cfg!(unix) && removed {
        std::fs::File::open(directory(reference_dir))?.sync_all()?;
    }
    Ok(())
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
    let mut removed = false;
    for entry in entries {
        let entry = entry?;
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        // A file this module never wrote is not its to remove.
        if !name.ends_with(&format!(".{EXTENSION}"))
            || living
                .iter()
                .any(|(slug, key)| member_of_token(slug, key, name).is_some())
        {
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

    const VOLUME: &str = "fadogen-shop-a1b2c3d4-mariadb12-data";

    #[test]
    fn a_token_is_read_back_for_its_member_alone() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            of_project(dir.path(), "shop", "a1b2c3d4").unwrap(),
            CopyDue::default(),
            "no directory means nothing is due"
        );

        mark(dir.path(), VOLUME, CopyMember::Database).unwrap();

        assert_eq!(
            of_project(dir.path(), "shop", "a1b2c3d4").unwrap(),
            CopyDue {
                database: true,
                cache: false
            }
        );
    }

    #[test]
    fn a_token_never_answers_for_another_project() {
        // `shop` under another identity, and a project whose slug extends
        // this one's: neither reads the token.
        let dir = tempfile::tempdir().unwrap();
        mark(dir.path(), VOLUME, CopyMember::Database).unwrap();

        for (slug, key) in [("shop", "ffffffff"), ("shop-a1b2c3d4", "mariadb12")] {
            assert_eq!(
                of_project(dir.path(), slug, key).unwrap(),
                CopyDue::default(),
                "{slug} {key}"
            );
        }
    }

    #[test]
    fn a_member_consumes_its_own_tokens_whatever_engine_they_were_written_for() {
        let dir = tempfile::tempdir().unwrap();
        mark(dir.path(), VOLUME, CopyMember::Database).unwrap();
        mark(
            dir.path(),
            "fadogen-shop-a1b2c3d4-mysql8-data",
            CopyMember::Database,
        )
        .unwrap();
        mark(
            dir.path(),
            "fadogen-shop-a1b2c3d4-redis8-data",
            CopyMember::Cache,
        )
        .unwrap();

        clear(dir.path(), "shop", "a1b2c3d4", CopyMember::Database).unwrap();

        assert_eq!(
            of_project(dir.path(), "shop", "a1b2c3d4").unwrap(),
            CopyDue {
                database: false,
                cache: true
            }
        );
    }

    #[test]
    fn the_orphan_sweep_removes_the_tokens_of_a_project_that_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        mark(dir.path(), VOLUME, CopyMember::Database).unwrap();
        mark(
            dir.path(),
            "fadogen-gone-e5f6a7b8-redis8-data",
            CopyMember::Cache,
        )
        .unwrap();
        let living =
            std::collections::HashMap::from([("shop".to_string(), "a1b2c3d4".to_string())]);

        assert!(remove_orphans(dir.path(), &living).unwrap());

        assert!(of_project(dir.path(), "shop", "a1b2c3d4").unwrap().database);
        assert_eq!(
            of_project(dir.path(), "gone", "e5f6a7b8").unwrap(),
            CopyDue::default()
        );
        assert!(!remove_orphans(dir.path(), &living).unwrap());
    }
}
