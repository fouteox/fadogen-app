//! Durable files shared by pending copies and volume witnesses.
//! Both use <volume>.<member>.<extension> under their own directory.

use std::collections::HashMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use super::copy_due::CopyMember;
use crate::domain::units::catalog;

pub(super) struct Record {
    pub path: PathBuf,
    pub volume: String,
    pub member: CopyMember,
}

pub(super) struct CopyFiles {
    directory: PathBuf,
    extension: &'static str,
}

impl CopyFiles {
    pub(super) fn new(reference_dir: &Path, extension: &'static str) -> Self {
        Self {
            directory: reference_dir.join(format!(".{extension}")),
            extension,
        }
    }

    pub(super) fn write(&self, volume: &str, member: CopyMember, content: &[u8]) -> io::Result<()> {
        std::fs::create_dir_all(&self.directory)?;
        let mut file = tempfile::NamedTempFile::new_in(&self.directory)?;
        file.write_all(content)?;
        file.as_file().sync_all()?;
        let name = format!("{volume}.{}.{}", member.in_token_name(), self.extension);
        file.persist(self.directory.join(name))
            .map_err(|e| e.error)?;
        self.sync()
    }

    pub(super) fn sync(&self) -> io::Result<()> {
        #[cfg(unix)]
        std::fs::File::open(&self.directory)?.sync_all()?;
        Ok(())
    }

    /// The catalog owns the volume grammar, including hyphens in slugs.
    /// Files without a recognized owner and member are never ours to delete.
    fn matching(&self, accept: impl Fn(&str, &str) -> bool) -> io::Result<Vec<Record>> {
        let entries = match std::fs::read_dir(&self.directory) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let mut records = Vec::new();
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let Some((stem, extension)) = name.rsplit_once('.') else {
                continue;
            };
            if extension != self.extension {
                continue;
            }
            let Some((volume, member)) = stem.rsplit_once('.') else {
                continue;
            };
            let Some(member) = CopyMember::ALL
                .into_iter()
                .find(|m| m.in_token_name() == member)
            else {
                continue;
            };
            let Some((slug, key)) = catalog::project_volume_owner(volume) else {
                continue;
            };
            if catalog::valid_project_slug(slug)
                && catalog::valid_volume_key(key)
                && accept(slug, key)
            {
                records.push(Record {
                    path: entry.path(),
                    volume: volume.into(),
                    member,
                });
            }
        }
        Ok(records)
    }

    pub(super) fn of_project(&self, slug: &str, key: &str) -> io::Result<Vec<Record>> {
        self.matching(|owner, identity| owner == slug && identity == key)
    }

    pub(super) fn remove_orphans(&self, living: &HashMap<String, String>) -> io::Result<bool> {
        let orphans =
            self.matching(|slug, key| living.get(slug).map(String::as_str) != Some(key))?;
        self.remove_all(orphans.into_iter().map(|record| record.path))
    }

    pub(super) fn remove_all(&self, paths: impl Iterator<Item = PathBuf>) -> io::Result<bool> {
        let mut removed = false;
        for path in paths {
            removed |= remove(&path)?;
        }
        if removed {
            self.sync()?;
        }
        Ok(removed)
    }
}

pub(super) fn remove(path: &Path) -> io::Result<bool> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unrelated_files_with_the_same_suffix_survive_the_orphan_sweep() {
        let dir = tempfile::tempdir().unwrap();
        for extension in ["copy-due", "copy-witness"] {
            let files = CopyFiles::new(dir.path(), extension);
            std::fs::create_dir_all(&files.directory).unwrap();
            for stem in [
                "notes",
                "notes.database",
                "fadogen-shop-a1b2c3d4-mysql8-data.private",
                "fadogen-bad_slug-key-mysql8-data.database",
            ] {
                let path = files.directory.join(format!("{stem}.{extension}"));
                std::fs::write(&path, "keep").unwrap();
                assert!(!files.remove_orphans(&HashMap::new()).unwrap());
                assert_eq!(std::fs::read_to_string(path).unwrap(), "keep");
            }
        }
    }

    #[test]
    fn slug_reuse_only_sweeps_the_previous_identity() {
        let dir = tempfile::tempdir().unwrap();
        let files = CopyFiles::new(dir.path(), "copy-witness");
        for key in ["11111111", "22222222"] {
            files
                .write(
                    &format!("fadogen-my-shop-{key}-redis8-data"),
                    CopyMember::Cache,
                    b"date",
                )
                .unwrap();
        }
        let living = HashMap::from([("my-shop".to_string(), "22222222".to_string())]);
        assert!(files.remove_orphans(&living).unwrap());
        assert!(files.of_project("my-shop", "11111111").unwrap().is_empty());
        assert_eq!(files.of_project("my-shop", "22222222").unwrap().len(), 1);
        assert!(!files.remove_orphans(&living).unwrap());
    }
}
