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
    use std::collections::BTreeMap;

    use yaml_rust2::{Yaml, YamlLoader, yaml::Hash};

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
        // host service must never ship again, no Cloudflare package repository,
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

    /// Where a task of the bundle asserts a mode on a path of deploy's home.
    struct HomeModeDeclaration {
        source: String,
        mode: String,
        directory: bool,
    }

    const DEPLOY_HOME: &str = "/home/{{ fadogen_target_user }}";

    /// Every name Ansible resolves to the file module.
    const FILE_MODULE: [&str; 3] = ["file", "ansible.builtin.file", "ansible.legacy.file"];

    /// Every mode the file module asserts under deploy's home, keyed by the
    /// path relative to that home, the home itself being the empty path.
    /// Tasks are found at any depth, so `block:` and play `tasks:` are covered,
    /// and a literal `loop` is expanded over `{{ item }}`.
    fn deploy_home_modes() -> BTreeMap<String, Vec<HomeModeDeclaration>> {
        let mut modes = BTreeMap::new();
        for file in bundle() {
            let path = file.relative_path.as_str();
            let source = if let Some(role) = path.strip_prefix("roles/") {
                if !path.contains("/tasks/") && !path.contains("/handlers/") {
                    continue;
                }
                role.split('/').next().unwrap_or(role).to_owned()
            } else if path.starts_with("playbooks/") {
                path.to_owned()
            } else {
                continue;
            };
            if !path.ends_with(".yml") && !path.ends_with(".yaml") {
                continue;
            }
            let text = std::str::from_utf8(file.contents).expect("tasks are UTF-8");
            let documents = YamlLoader::load_from_str(text)
                .unwrap_or_else(|err| panic!("{path} is not valid YAML: {err}"));
            for document in &documents {
                collect_home_modes(document, &source, &mut modes);
            }
        }
        modes
    }

    fn collect_home_modes(
        node: &Yaml,
        source: &str,
        modes: &mut BTreeMap<String, Vec<HomeModeDeclaration>>,
    ) {
        match node {
            Yaml::Array(items) => {
                for item in items {
                    collect_home_modes(item, source, modes);
                }
            }
            Yaml::Hash(task) => {
                reject_indirect_file_action(task, source);
                let module = FILE_MODULE
                    .iter()
                    .find_map(|name| task.get(&Yaml::from_str(name)));
                match module {
                    Some(Yaml::Hash(args)) => {
                        // A YAML merge key would hand the module arguments this
                        // scan never reads.
                        assert!(
                            !args.contains_key(&Yaml::from_str("<<")),
                            "{source} merges a file action's arguments from an anchor"
                        );
                        // Ansible merges task-level `args` into the module's.
                        assert!(
                            !task.contains_key(&Yaml::from_str("args")),
                            "{source} splits a file action's arguments into task-level args"
                        );
                        record_home_mode(task, args, source, modes);
                    }
                    Some(other) => {
                        panic!("{source} writes a file action as {other:?}, not as a mapping")
                    }
                    None => {}
                }
                for value in task.values() {
                    collect_home_modes(value, source, modes);
                }
            }
            _ => {}
        }
    }

    /// The `action` and `local_action` forms name their module in a value
    /// rather than a key, so the scan would not see a file action written so.
    fn reject_indirect_file_action(task: &Hash, source: &str) {
        for key in ["action", "local_action"] {
            let module = match task.get(&Yaml::from_str(key)) {
                Some(Yaml::String(line)) => line.split_whitespace().next(),
                Some(Yaml::Hash(action)) => {
                    action.get(&Yaml::from_str("module")).and_then(Yaml::as_str)
                }
                _ => None,
            };
            assert!(
                !module.is_some_and(|module| FILE_MODULE.contains(&module)),
                "{source} writes a file action through {key}"
            );
        }
    }

    fn record_home_mode(
        task: &Hash,
        args: &Hash,
        source: &str,
        modes: &mut BTreeMap<String, Vec<HomeModeDeclaration>>,
    ) {
        // `dest` and `name` are the file module's aliases of `path`.
        let Some(path) = ["path", "dest", "name"]
            .into_iter()
            .find_map(|key| args.get(&Yaml::from_str(key)).and_then(Yaml::as_str))
        else {
            panic!("{source} has a file action whose target this scan cannot read");
        };
        // Checked on the whole path, so a non-canonical spelling cannot hide
        // deploy's home from the prefix match below.
        assert!(
            !path
                .trim()
                .split('/')
                .skip(1)
                .any(|part| matches!(part, "" | "." | ".."))
                || path.trim() == "/",
            "{source} spells {path} in a non-canonical form"
        );
        // The file module expands `~user` and environment variables after
        // YAML parsing, so such a path could name deploy's home unseen.
        assert!(
            !path.trim().starts_with('~') && !path.contains('$'),
            "{source} leaves {path} to user or variable expansion"
        );
        // Read on every file action, whatever its path: a link reaches its
        // `src`, which may lie in deploy's home when the path does not.
        let state = match args.get(&Yaml::from_str("state")) {
            None => None,
            Some(Yaml::String(state))
                if ["absent", "directory", "file", "hard", "link", "touch"]
                    .contains(&state.as_str()) =>
            {
                Some(state.as_str())
            }
            Some(other) => {
                panic!("{source} gives {path} a state {other:?} this scan cannot resolve")
            }
        };
        // A link shares its mode with another name the scan keys separately,
        // so two declarations on one inode would never meet.
        assert!(
            !(matches!(state, Some("hard" | "link")) && args.contains_key(&Yaml::from_str("mode"))),
            "{source} sets a mode through a link at {path}"
        );
        let Some(relative) = path.trim().strip_prefix(DEPLOY_HOME) else {
            // Any other spelling of deploy's home would escape both checks.
            assert!(
                !path.contains("fadogen_target_user") && !path.trim().starts_with("/home/deploy"),
                "{source} spells deploy's home in {path} other than as {DEPLOY_HOME}"
            );
            // A template renders after this scan, so it could still land in
            // deploy's home. Only a literal first level other than `/home`,
            // or the admin's home, keeps it provably elsewhere.
            if path.contains('{') {
                let path = path.trim();
                let first = path.strip_prefix('/').and_then(|rest| rest.split_once('/'));
                assert!(
                    matches!(first, Some((level, _)) if level != "home" && !level.contains('{'))
                        || path.starts_with("/home/{{ fadogen_admin_user }}/"),
                    "{source} templates {path}, which could render inside deploy's home"
                );
            }
            return;
        };
        let directory = state == Some("directory");
        // A recursive mode reaches paths the scan keys separately, so a task on
        // one of them could flip it without the comparison seeing both.
        assert!(
            !args.contains_key(&Yaml::from_str("recurse")),
            "{source} sets a mode recursively under {path}"
        );
        // A directory created without a mode takes whatever the umask gives,
        // which neither check could see.
        let Some(mode) = args.get(&Yaml::from_str("mode")) else {
            assert!(
                !directory,
                "{source} creates {path} without an explicit mode"
            );
            return;
        };
        let mode = match mode {
            Yaml::String(mode) => mode.clone(),
            Yaml::Integer(mode) => mode.to_string(),
            other => panic!("{source} declares a non-scalar mode {other:?} on {path}"),
        };
        assert!(
            !mode.contains('{'),
            "{source} templates the mode of {path}, which this scan cannot resolve"
        );
        let items: Vec<String> = if relative.contains("{{ item }}") {
            let Some(Yaml::Array(items)) = task.get(&Yaml::from_str("loop")) else {
                panic!("{source} loops over {path} without a literal loop to expand");
            };
            items
                .iter()
                .map(|item| {
                    let item = item
                        .as_str()
                        .unwrap_or_else(|| panic!("{source} loops over a non-string {item:?}"));
                    relative.replace("{{ item }}", item)
                })
                .collect()
        } else {
            vec![relative.to_owned()]
        };
        for item in items {
            // Any brace left is a Jinja delimiter the scan cannot render. Only
            // the leaf may keep one, such as the DNS module level of the
            // dns01_token role: its ancestors stay literal and compared, and
            // the leaf is keyed by its source text and still owner-only.
            let parent = item.rsplit_once('/').map_or("", |(parent, _)| parent);
            assert!(
                !parent.contains('{'),
                "{source} templates {path} in a way this scan cannot resolve"
            );
            let item = item.trim_matches('/');
            // Two spellings of one path would hold one mode each and never
            // meet in the comparison.
            assert!(
                item.is_empty() || item.split('/').all(|part| !matches!(part, "" | "." | "..")),
                "{source} spells {path} in a non-canonical form"
            );
            modes
                .entry(item.to_owned())
                .or_default()
                .push(HomeModeDeclaration {
                    source: source.to_owned(),
                    mode: mode.clone(),
                    directory,
                });
        }
    }

    #[test]
    fn scan_sees_the_config_directory_from_both_roles() {
        // Guards the scan itself: `.config` is created by the podman role and
        // by the production proxy role, so an empty result means the parser
        // stopped seeing the tasks, not that the modes agree.
        let modes = deploy_home_modes();
        let sources: Vec<&str> = modes
            .get(".config")
            .map(|declarations| declarations.iter().map(|d| d.source.as_str()).collect())
            .unwrap_or_default();
        assert!(sources.contains(&"podman"), "found {sources:?}");
        assert!(sources.contains(&"production_proxy"), "found {sources:?}");
    }

    #[test]
    fn every_deploy_home_path_has_a_single_mode() {
        // Two tasks asserting different modes on one directory flip it on every
        // run, which breaks the change-free second re-provisioning pass.
        for (path, declarations) in deploy_home_modes() {
            let first = &declarations[0].mode;
            assert!(
                declarations.iter().all(|d| &d.mode == first),
                "~/{path} is declared with conflicting modes: {}",
                declarations
                    .iter()
                    .map(|d| format!("{} by {}", d.mode, d.source))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
    }

    #[test]
    fn every_deploy_home_directory_is_owner_only() {
        // Only deploy reads its home: the Quadlet generator, rootless Podman
        // and the deployment runtime all run as deploy, and the Podman secret
        // store relies on nothing else traversing it.
        for (path, declarations) in deploy_home_modes() {
            for declaration in declarations.iter().filter(|d| d.directory) {
                assert_eq!(
                    declaration.mode, "0700",
                    "~/{path} is created by {} in a mode other than 0700",
                    declaration.source
                );
            }
        }
    }

    #[test]
    fn only_the_deposit_touches_the_dns01_token_and_no_task_removes_proxy_files() {
        // Re-provisioning and a new proxy preparation keep the deposited
        // DNS-01 token: no other role names its directory, and no task
        // removes anything under the proxy's configuration directory.
        for file in bundle() {
            let contents = String::from_utf8_lossy(file.contents);
            if contents.contains("fadogen/caddy/dns01") {
                assert!(
                    file.relative_path.starts_with("roles/dns01_token/"),
                    "{} names the DNS-01 token directory",
                    file.relative_path
                );
            }
            if file.relative_path.ends_with(".yml") && contents.contains("fadogen/caddy") {
                for removal in ["state: absent", "rm ", "rmdir", "unlink", "shred"] {
                    assert!(
                        !contents.contains(removal),
                        "{} removes a path near the proxy configuration: {removal}",
                        file.relative_path
                    );
                }
            }
        }
        let files = bundle();
        let paths: Vec<&str> = files.iter().map(|f| f.relative_path.as_str()).collect();
        assert!(paths.contains(&"playbooks/configure-dns01-token.yml"));
    }

    #[test]
    fn bundle_files_are_non_empty() {
        let files = bundle();
        assert!(!files.is_empty());
        assert!(files.iter().all(|f| !f.contents.is_empty()));
    }
}
