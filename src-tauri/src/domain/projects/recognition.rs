//! Evidence at known paths only. A dependency's manifest deep inside an
//! unrelated directory must never turn that directory into a project.
use std::{fs, io, path::Path};

pub(super) const MARKERS: &[&str] = &[
    "artisan",
    "public/index.php",
    "index.php",
    "composer.json",
    "package.json",
    "index.html",
    "public/index.html",
    "Cargo.toml",
    "go.mod",
    "go.work",
    "pnpm-workspace.yaml",
];

/// File presence survives a manifest being edited or a checkout in progress.
/// An unreadable directory cannot be confidently classified as an ordinary folder.
pub(super) fn has_project_files(root: &Path) -> bool {
    MARKERS
        .iter()
        .any(|marker| match fs::metadata(root.join(marker)) {
            Ok(meta) => meta.is_file(),
            Err(e) => !matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_files_at_known_paths_count() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        assert!(!has_project_files(root));
        for file in [
            ".env",
            "README.md",
            ".git/config",
            "node_modules/pkg/package.json",
            "vendor/index.php",
        ] {
            let path = root.join(file);
            fs::create_dir_all(path.parent().unwrap())?;
            fs::write(path, "")?;
        }
        assert!(!has_project_files(root));
        for marker in MARKERS {
            let path = root.join(marker);
            fs::create_dir_all(&path)?;
            assert!(!has_project_files(root), "{marker}");
            fs::remove_dir(&path)?;
            fs::write(&path, "")?;
            assert!(has_project_files(root), "{marker}");
            fs::remove_file(path)?;
            assert!(!has_project_files(root), "{marker}");
        }
        Ok(())
    }
}
