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

use super::copy_files::CopyFiles;
use serde::Serialize;
use std::path::Path;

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

fn files(reference_dir: &Path) -> CopyFiles {
    CopyFiles::new(reference_dir, EXTENSION)
}

/// Writes the token of one member, named after its volume. Synced, file
/// and directory: the mode write that follows must never outlive it.
pub fn mark(reference_dir: &Path, volume: &str, member: CopyMember) -> std::io::Result<()> {
    files(reference_dir).write(volume, member, b"#")
}

/// Which members of this project are still owed their data. Read by
/// member and not by volume: a token written for a member whose engine the
/// `.env` has since changed still says the project's data never crossed.
///
/// An indeterminate read is an error, never "nothing due": collapsing it
/// would let a gesture succeed on an empty member.
pub fn of_project(reference_dir: &Path, slug: &str, volume_key: &str) -> std::io::Result<CopyDue> {
    let mut due = CopyDue::default();
    for record in files(reference_dir).of_project(slug, volume_key)? {
        match record.member {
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
    let files = files(reference_dir);
    let records = files.of_project(slug, volume_key)?;
    files.remove_all(
        records
            .into_iter()
            .filter(|r| r.member == member)
            .map(|r| r.path),
    )?;
    Ok(())
}

/// Removes the tokens no living project claims, `living` mapping each
/// living slug to its volume key. Answers whether anything was removed.
pub fn remove_orphans(
    reference_dir: &Path,
    living: &std::collections::HashMap<String, String>,
) -> std::io::Result<bool> {
    files(reference_dir).remove_orphans(living)
}

#[cfg(test)]
mod tests;
