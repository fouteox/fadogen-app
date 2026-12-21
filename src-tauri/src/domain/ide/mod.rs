//! IDE domain - editor detection and project opening.

pub mod model;

#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(windows, path = "windows.rs")]
mod platform;

#[cfg(not(target_os = "macos"))]
fn path_directories() -> Vec<std::path::PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .filter(|dir| dir.is_absolute())
        .collect()
}

/// Native JetBrains installers include the version in the directory name.
#[cfg(not(target_os = "macos"))]
fn installations(root: &std::path::Path, product: &str) -> Vec<std::path::PathBuf> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut dirs: Vec<_> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let name = name.to_str()?;
            let prefix = name.get(..product.len())?;
            if !prefix.eq_ignore_ascii_case(product) {
                return None;
            }
            let rest = &name[product.len()..];
            (rest.is_empty() || rest.starts_with([' ', '-'])).then(|| entry.path())
        })
        .collect();
    dirs.sort_unstable_by(|a, b| b.cmp(a));
    dirs
}
