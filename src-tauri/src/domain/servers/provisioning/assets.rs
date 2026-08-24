//! The Ansible playbook + roles bundle, embedded at compile time.
//!
//! The source tree lives in `src-tauri/ansible/` as plain files, so playbooks
//! stay editable and lintable without touching Rust. `include_dir!` embeds the
//! whole tree; [`bundle`] flattens it into uploadable [`RemoteFile`]s, so adding
//! a role file requires no code change.

use include_dir::{Dir, include_dir};

use super::transfer::RemoteFile;

static ANSIBLE_DIR: Dir<'_> = include_dir!("$CARGO_MANIFEST_DIR/ansible");

/// Flattens the embedded Ansible tree into an uploadable bundle, with paths
/// relative to the bundle root and normalized to POSIX separators (the targets
/// are always Linux).
pub fn bundle() -> Vec<RemoteFile> {
    let mut files = Vec::new();
    collect(&ANSIBLE_DIR, &mut files);
    files
}

fn collect(dir: &'static Dir<'static>, out: &mut Vec<RemoteFile>) {
    for file in dir.files() {
        out.push(RemoteFile {
            relative_path: file.path().to_string_lossy().replace('\\', "/"),
            contents: file.contents(),
        });
    }
    for sub_dir in dir.dirs() {
        collect(sub_dir, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundle_contains_the_core_assets() {
        let files = bundle();
        let paths: Vec<&str> = files.iter().map(|f| f.relative_path.as_str()).collect();

        assert!(paths.contains(&"ansible.cfg"));
        assert!(paths.contains(&"playbooks/provision-server.yml"));
        assert!(paths.contains(&"playbooks/rotate-keys.yml"));
        assert!(paths.iter().any(|p| p.starts_with("roles/podman/")));
        assert!(paths.iter().any(|p| p.starts_with("roles/firewall/")));
        assert!(paths.iter().any(|p| p.starts_with("roles/preflight/")));
        assert!(paths.iter().any(|p| p.starts_with("roles/cloudflared/")));
        // The connector ships as a rootless Quadlet Unit templated by the
        // cloudflared role (ADR 0005).
        assert!(paths.contains(&"roles/cloudflared/templates/cloudflared.container.j2"));
    }

    #[test]
    fn bundle_carries_no_host_cloudflared_install() {
        // cloudflared is a rootless Unit under deploy (ADR 0005): the apt-repo
        // host service must never ship again — no Cloudflare package repository,
        // no `cloudflared service install`. Scanned at content level so a stray
        // task in any role or playbook fails the build, not just a known path.
        for file in bundle() {
            let contents = String::from_utf8_lossy(file.contents);
            assert!(
                !contents.contains("pkg.cloudflare.com"),
                "{} reintroduces the Cloudflare apt repository",
                file.relative_path
            );
            assert!(
                !contents.contains("cloudflared service install"),
                "{} reintroduces the host cloudflared service",
                file.relative_path
            );
        }
    }

    #[test]
    fn bundle_carries_no_docker_era_assets() {
        // The Docker/Swarm/Traefik server stack is gone (clean cutover): the
        // Traefik role and the DNS-provider playbook (its only consumer) must
        // never ship again, and no HTTP proxy is set up until site deployment.
        let files = bundle();
        let paths: Vec<&str> = files.iter().map(|f| f.relative_path.as_str()).collect();

        assert!(!paths.iter().any(|p| p.starts_with("roles/traefik/")));
        assert!(!paths.contains(&"playbooks/add-dns-provider.yml"));
    }

    #[test]
    fn bundle_files_are_non_empty() {
        let files = bundle();
        assert!(!files.is_empty());
        assert!(files.iter().all(|f| !f.contents.is_empty()));
    }
}
