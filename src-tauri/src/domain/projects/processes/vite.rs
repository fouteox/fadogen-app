use crate::infra::paths;
use std::io;
use std::path::PathBuf;

const CONFIG: &str = include_str!("vite.localhost.mjs");

/// Writes the Vite config that publishes a project on `localhost`, and returns
/// its path. Every project starts with the same file.
pub fn localhost_config() -> io::Result<PathBuf> {
    let dir = paths::scripts_dir().map_err(io::Error::other)?;
    std::fs::create_dir_all(&dir)?;
    let path = dir.join("vite.localhost.mjs");
    if !std::fs::read_to_string(&path).is_ok_and(|current| current == CONFIG) {
        crate::domain::services::mode::units::write_atomically(&path, CONFIG)?;
    }
    Ok(path)
}
