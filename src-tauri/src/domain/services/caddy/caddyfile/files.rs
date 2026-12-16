use super::site::{project_caddyfile_content, tunnel_caddyfile_content};
use super::*;

// Dots never occur in a project slug. A project named shop-tunnel and
// the tunnel of shop must coexist in the same import directory.
const TUNNEL_SUFFIX: &str = ".tunnel.caddy";

pub(in crate::domain::services::caddy) fn is_tunnel_file(name: &str) -> bool {
    name.ends_with(TUNNEL_SUFFIX)
}

pub(in crate::domain::services::caddy) fn project_file_name(project: &Project) -> String {
    format!("{}.caddy", project_hostname_slug(project))
}

fn tunnel_file_name(slug: &str) -> String {
    format!("{slug}{TUNNEL_SUFFIX}")
}

fn remove_if_present(path: &Path) -> Result<bool> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

/// Writes content to a file only if it differs from the existing content.
/// Returns true if the file was written (content changed or file was new).
fn write_if_changed(path: &Path, content: &str) -> Result<bool> {
    if std::fs::read_to_string(path).is_ok_and(|existing| existing == content) {
        return Ok(false);
    }
    std::fs::write(path, content)
        .map_err(|e| ServiceError::ConfigGeneration(format!("{}: {}", path.display(), e)))?;
    Ok(true)
}

/// Writes (or removes, when the project yields no content) a project's
/// Caddyfile. Returns true if something changed on disk.
pub fn write_project_caddyfile(project: &Project, targets: &ProjectProxyTargets) -> Result<bool> {
    let path = paths::caddy_projects_dir()?.join(project_file_name(project));
    match project_caddyfile_content(project, targets)? {
        Some(content) => write_if_changed(&path, &content),
        None => remove_if_present(&path),
    }
}

pub fn remove_project_caddyfile(project: &Project) -> Result<bool> {
    remove_if_present(&paths::caddy_projects_dir()?.join(project_file_name(project)))
}

/// Writes a tunnel Caddyfile for password-protected public access.
/// The file is imported by `import projects/*` in the main Caddyfile.
/// Uses TLS internal since cloudflared connects via HTTPS with `--no-tls-verify`.
/// Returns true if content changed.
pub fn write_tunnel_caddyfile(
    project: &Project,
    public_hostname: &str,
    password_hash: Option<&str>,
    default_php_version: &str,
) -> Result<bool> {
    let hostname = project_hostname_slug(project);
    let projects_dir = paths::caddy_projects_dir()?;
    let caddyfile_path = projects_dir.join(tunnel_file_name(&hostname));
    let content =
        tunnel_caddyfile_content(project, public_hostname, password_hash, default_php_version)?;
    write_if_changed(&caddyfile_path, &content)
}

/// Removes a tunnel Caddyfile for a project, keyed like the writer.
pub fn remove_tunnel_caddyfile(project: &Project) -> Result<()> {
    let file = tunnel_file_name(&project_hostname_slug(project));
    remove_if_present(&paths::caddy_projects_dir()?.join(file)).map(|_| ())
}

/// Removes all tunnel Caddyfiles (called during shutdown/cleanup).
pub fn remove_all_tunnel_caddyfiles() {
    let Ok(projects_dir) = paths::caddy_projects_dir() else {
        return;
    };

    clear_tunnels(&projects_dir);
}

fn clear_tunnels(projects_dir: &Path) {
    let Ok(entries) = std::fs::read_dir(projects_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let filename = entry.file_name().to_string_lossy().to_string();
        if is_tunnel_file(&filename)
            && let Err(error) = remove_if_present(&entry.path())
        {
            log::warn!("[Caddy] Tunnel file {filename} could not be removed: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cleanup_preserves_a_project_whose_name_ends_in_tunnel() {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("shop-tunnel.caddy");
        let tunnel = root.path().join(tunnel_file_name("shop"));
        std::fs::write(&project, "project").unwrap();
        std::fs::write(&tunnel, "tunnel").unwrap();
        clear_tunnels(root.path());
        assert_eq!(std::fs::read_to_string(&project).unwrap(), "project");
        assert!(!tunnel.exists());
        assert!(remove_if_present(&project).unwrap());
        assert!(!remove_if_present(&project).unwrap());
    }
}
