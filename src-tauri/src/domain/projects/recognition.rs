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
