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
    use std::collections::{BTreeMap, BTreeSet};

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
    #[derive(Clone)]
    struct HomeModeDeclaration {
        source: String,
        mode: String,
        directory: bool,
    }

    const DEPLOY_HOME: &str = "/home/{{ fadogen_target_user }}";

    /// Every name Ansible resolves to the file module.
    const FILE_MODULE: [&str; 3] = ["file", "ansible.builtin.file", "ansible.legacy.file"];

    /// What the scan reads from one playbook or role tasks file.
    #[derive(Clone, Default)]
    struct TaskScan {
        /// Every mode the file module asserts under deploy's home, keyed by
        /// the path relative to that home, the home itself being the empty path.
        home_modes: BTreeMap<String, Vec<HomeModeDeclaration>>,
        /// Every role played through `roles:`, `import_role` or `include_role`.
        roles: BTreeSet<String>,
        /// Whether a task runs `podman secret create`.
        stores_podman_secret: bool,
    }

    impl TaskScan {
        fn merge(&mut self, other: TaskScan) {
            for (path, declarations) in other.home_modes {
                self.home_modes
                    .entry(path)
                    .or_default()
                    .extend(declarations);
            }
            self.roles.extend(other.roles);
            self.stores_podman_secret |= other.stores_podman_secret;
        }

        /// Whether the scanned tasks create deploy's home itself in the
        /// owner-only mode, the scan having refused any other owner.
        fn protects_deploy_home(&self) -> bool {
            self.home_modes.get("").is_some_and(|declarations| {
                declarations.iter().any(|d| d.directory && d.mode == "0700")
            })
        }
    }

    /// Scans one playbook or role tasks file, named `source` in every refusal.
    /// Tasks are found at any depth, so `block:` and play `tasks:` are covered,
    /// and a literal `loop` is expanded over `{{ item }}`.
    fn scan_tasks(text: &str, source: &str) -> TaskScan {
        let documents = YamlLoader::load_from_str(text)
            .unwrap_or_else(|err| panic!("{source} is not valid YAML: {err}"));
        let mut scan = TaskScan::default();
        for document in &documents {
            collect_tasks(document, source, &mut scan);
        }
        scan
    }

    /// The bundle's playbooks keyed by path, and its roles' tasks and handlers
    /// merged per role name.
    struct BundleScan {
        playbooks: BTreeMap<String, TaskScan>,
        roles: BTreeMap<String, TaskScan>,
    }

    fn scan_bundle() -> BundleScan {
        let mut scan = BundleScan {
            playbooks: BTreeMap::new(),
            roles: BTreeMap::new(),
        };
        for file in bundle() {
            let path = file.relative_path.as_str();
            if !path.ends_with(".yml") && !path.ends_with(".yaml") {
                continue;
            }
            let text = std::str::from_utf8(file.contents).expect("tasks are UTF-8");
            if let Some(role_path) = path.strip_prefix("roles/") {
                if !path.contains("/tasks/") && !path.contains("/handlers/") {
                    continue;
                }
                let role = role_path.split('/').next().unwrap_or(role_path);
                scan.roles
                    .entry(role.to_owned())
                    .or_default()
                    .merge(scan_tasks(text, role));
            } else if path.starts_with("playbooks/") {
                scan.playbooks
                    .insert(path.to_owned(), scan_tasks(text, path));
            }
        }
        scan
    }

    impl BundleScan {
        /// Every mode the file module asserts under deploy's home across the
        /// whole bundle.
        fn deploy_home_modes(self) -> BTreeMap<String, Vec<HomeModeDeclaration>> {
            let mut all = TaskScan::default();
            for scan in self.playbooks.into_values().chain(self.roles.into_values()) {
                all.merge(scan);
            }
            all.home_modes
        }

        /// What a run of `playbook` plays: its own tasks and those of every
        /// bundled role it reaches. A namespaced role comes from Galaxy and is
        /// not scanned.
        fn played(&self, playbook: &str) -> TaskScan {
            let mut played = TaskScan::default();
            played.merge(
                self.playbooks
                    .get(playbook)
                    .unwrap_or_else(|| panic!("{playbook} is not in the bundle"))
                    .clone(),
            );
            let mut seen = BTreeSet::new();
            let mut pending: Vec<String> = played.roles.iter().cloned().collect();
            while let Some(role) = pending.pop() {
                if !seen.insert(role.clone()) {
                    continue;
                }
                let Some(scan) = self.roles.get(&role) else {
                    assert!(
                        role.contains('.'),
                        "{playbook} plays {role}, absent from the bundle"
                    );
                    continue;
                };
                pending.extend(scan.roles.iter().cloned());
                played.merge(scan.clone());
            }
            played
        }
    }

    fn collect_tasks(node: &Yaml, source: &str, scan: &mut TaskScan) {
        match node {
            Yaml::Array(items) => {
                for item in items {
                    collect_tasks(item, source, scan);
                }
            }
            Yaml::Hash(task) => {
                reject_indirect_file_action(task, source);
                collect_roles(task, source, &mut scan.roles);
                scan.stores_podman_secret |= creates_podman_secret(task, source);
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
                        record_home_mode(task, args, source, &mut scan.home_modes);
                    }
                    Some(other) => {
                        panic!("{source} writes a file action as {other:?}, not as a mapping")
                    }
                    None => {}
                }
                for value in task.values() {
                    collect_tasks(value, source, scan);
                }
            }
            _ => {}
        }
    }

    /// Every name Ansible resolves to a role import or include.
    const ROLE_MODULES: [&str; 6] = [
        "import_role",
        "include_role",
        "ansible.builtin.import_role",
        "ansible.builtin.include_role",
        "ansible.legacy.import_role",
        "ansible.legacy.include_role",
    ];

    /// Records the roles a play lists and those a task imports or includes.
    fn collect_roles(task: &Hash, source: &str, roles: &mut BTreeSet<String>) {
        let mut named = Vec::new();
        if let Some(Yaml::Array(entries)) = task.get(&Yaml::from_str("roles")) {
            for entry in entries {
                named.push(match entry {
                    Yaml::Hash(entry) => entry
                        .get(&Yaml::from_str("role"))
                        .or_else(|| entry.get(&Yaml::from_str("name"))),
                    other => Some(other),
                });
            }
        }
        for module in ROLE_MODULES {
            if let Some(args) = task.get(&Yaml::from_str(module)) {
                named.push(
                    args.as_hash()
                        .and_then(|args| args.get(&Yaml::from_str("name"))),
                );
            }
        }
        for name in named {
            let name = name
                .and_then(Yaml::as_str)
                .filter(|name| !name.contains('{'))
                .unwrap_or_else(|| panic!("{source} plays a role this scan cannot name"));
            roles.insert(name.to_owned());
        }
    }

    /// Every name Ansible resolves to a module that runs a command.
    const COMMAND_MODULES: [&str; 6] = [
        "command",
        "shell",
        "ansible.builtin.command",
        "ansible.builtin.shell",
        "ansible.legacy.command",
        "ansible.legacy.shell",
    ];

    /// Whether the task runs `podman secret create`, in free form, `cmd` or
    /// `argv`.
    fn creates_podman_secret(task: &Hash, source: &str) -> bool {
        // A secret module would store a secret this reading never sees.
        assert!(
            !task
                .keys()
                .filter_map(Yaml::as_str)
                .any(|key| key.ends_with("podman_secret")),
            "{source} stores a Podman secret through a module this scan cannot read"
        );
        COMMAND_MODULES
            .iter()
            .filter_map(|module| task.get(&Yaml::from_str(module)))
            .any(|args| {
                let words: Vec<&str> = match args {
                    Yaml::String(line) => line.split_whitespace().collect(),
                    Yaml::Hash(args) => match (
                        args.get(&Yaml::from_str("argv")),
                        args.get(&Yaml::from_str("cmd")).and_then(Yaml::as_str),
                    ) {
                        (Some(Yaml::Array(argv)), _) => {
                            argv.iter().filter_map(Yaml::as_str).collect()
                        }
                        (_, Some(line)) => line.split_whitespace().collect(),
                        _ => Vec::new(),
                    },
                    _ => Vec::new(),
                };
                words
                    .windows(3)
                    .any(|window| window == ["podman", "secret", "create"])
            })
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

    /// Template expressions a scanned path may keep besides deploy's home and
    /// a literal loop's `{{ item }}`. Each renders as one path level, never a
    /// `/` or a `..`, so it cannot carry a path into or out of deploy's home.
    const TRUSTED_EXPRESSIONS: [&str; 3] = [
        // The admin account, a user name distinct from deploy.
        "{{ fadogen_admin_user }}",
        // A numeric uid read from `id -u`.
        "{{ rootless_network_uid.stdout | trim }}",
        // The dns01_token role asserts `<module>/<zone>.token`, so its dirname
        // is the module alone.
        "{{ fadogen_dns01_token_path | dirname }}",
    ];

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
        let path = path.trim();
        let state = match args.get(&Yaml::from_str("state")) {
            None => None,
            Some(Yaml::String(state))
                if ["absent", "directory", "file", "touch"].contains(&state.as_str()) =>
            {
                Some(state.as_str())
            }
            // A link gives an inode a second name, which a later task could
            // set a mode on without the comparison seeing both.
            Some(other) => {
                panic!("{source} gives {path} a state {other:?} this scan cannot resolve")
            }
        };
        let rendered: Vec<String> = if path.contains("{{ item }}") {
            let Some(Yaml::Array(items)) = task.get(&Yaml::from_str("loop")) else {
                panic!("{source} loops over {path} without a literal loop to expand");
            };
            items
                .iter()
                .map(|item| {
                    let item = item
                        .as_str()
                        .unwrap_or_else(|| panic!("{source} loops over a non-string {item:?}"));
                    path.replace("{{ item }}", item)
                })
                .collect()
        } else {
            vec![path.to_owned()]
        };
        let mut relatives = Vec::new();
        for rendered in &rendered {
            // The file module expands `~user` and environment variables after
            // YAML parsing, so such a path could name deploy's home unseen.
            assert!(
                !rendered.starts_with('~') && !rendered.contains('$'),
                "{source} leaves {rendered} to user or variable expansion"
            );
            // Two spellings of one path would hold one mode each and never
            // meet in the comparison, or hide deploy's home from the prefix.
            assert!(
                rendered == "/"
                    || !rendered
                        .split('/')
                        .skip(1)
                        .any(|part| matches!(part, "" | "." | "..")),
                "{source} spells {rendered} in a non-canonical form"
            );
            let relative = rendered.strip_prefix(DEPLOY_HOME);
            // Any template left renders after this scan, so it could move the
            // path into deploy's home or between two of its keys.
            let untrusted = TRUSTED_EXPRESSIONS
                .iter()
                .fold(relative.unwrap_or(rendered).to_owned(), |rest, trusted| {
                    rest.replace(trusted, "")
                });
            assert!(
                !untrusted.contains('{'),
                "{source} templates {rendered} in a way this scan cannot resolve"
            );
            match relative {
                Some(relative) => relatives.push(relative.trim_matches('/').to_owned()),
                // Any other spelling of deploy's home would escape both checks.
                None => assert!(
                    !rendered.contains("fadogen_target_user")
                        && !rendered.starts_with("/home/deploy"),
                    "{source} spells deploy's home in {rendered} other than as {DEPLOY_HOME}"
                ),
            }
        }
        if relatives.is_empty() {
            return;
        }
        let directory = state == Some("directory");
        // The playbooks run as root, so a directory created without deploy as
        // its owner and group belongs to root, and deploy can no longer write
        // under it.
        if directory {
            for key in ["owner", "group"] {
                assert!(
                    args.get(&Yaml::from_str(key))
                        .and_then(Yaml::as_str)
                        .is_some_and(|value| value.trim() == "{{ fadogen_target_user }}"),
                    "{source} creates {path} without deploy as its {key}"
                );
            }
        }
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
        for relative in relatives {
            modes
                .entry(relative)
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
        let modes = scan_bundle().deploy_home_modes();
        let sources: Vec<&str> = modes
            .get(".config")
            .map(|declarations| declarations.iter().map(|d| d.source.as_str()).collect())
            .unwrap_or_default();
        assert!(sources.contains(&"podman"), "found {sources:?}");
        assert!(sources.contains(&"production_proxy"), "found {sources:?}");
    }

    /// A task creating `~/.foo` in the owner-only mode, with `ownership` as
    /// the file action's owner lines.
    fn home_directory_task(ownership: &str) -> String {
        format!(
            r#"
- name: Create a directory under deploy's home
  ansible.builtin.file:
    path: "/home/{{{{ fadogen_target_user }}}}/.foo"
    state: directory
{ownership}    mode: "0700"
"#
        )
    }

    #[test]
    fn scan_accepts_a_home_directory_owned_by_deploy() {
        let task = home_directory_task(
            "    owner: \"{{ fadogen_target_user }}\"\n    group: \"{{ fadogen_target_user }}\"\n",
        );
        let scan = scan_tasks(&task, "fixture");
        assert!(scan.home_modes.contains_key(".foo"));
    }

    #[test]
    #[should_panic(
        expected = "fixture creates /home/{{ fadogen_target_user }}/.foo without deploy as its owner"
    )]
    fn scan_refuses_a_home_directory_without_an_owner() {
        let task = home_directory_task("    group: \"{{ fadogen_target_user }}\"\n");
        scan_tasks(&task, "fixture");
    }

    #[test]
    #[should_panic(
        expected = "fixture creates /home/{{ fadogen_target_user }}/.foo without deploy as its owner"
    )]
    fn scan_refuses_a_home_directory_owned_by_root() {
        let task =
            home_directory_task("    owner: root\n    group: \"{{ fadogen_target_user }}\"\n");
        scan_tasks(&task, "fixture");
    }

    #[test]
    #[should_panic(
        expected = "fixture creates /home/{{ fadogen_target_user }}/.foo without deploy as its group"
    )]
    fn scan_refuses_a_home_directory_in_another_group() {
        let task = home_directory_task(
            "    owner: \"{{ fadogen_target_user }}\"\n    group: \"{{ fadogen_admin_user }}\"\n",
        );
        scan_tasks(&task, "fixture");
    }

    #[test]
    fn scan_sees_the_connector_store_a_podman_secret() {
        // Guards the ordering check below: the tunnel playbook reaches the
        // cloudflared role, whose token is the secret the home protects, so a
        // miss means the role closure or the command reading went blind.
        let bundle = scan_bundle();
        assert!(
            bundle
                .played("playbooks/cloudflare-tunnel.yml")
                .stores_podman_secret
        );
        assert!(
            !bundle
                .played("playbooks/prepare-ssh.yml")
                .stores_podman_secret
        );
    }

    #[test]
    fn every_provisioning_flow_protects_deploy_home_before_any_podman_secret() {
        // The Podman secret store keeps `type=env` values in 0644 files, so
        // the owner-only home is their real protection. The check works per
        // playbook: a declaration in the playbook that stores the secret does
        // not count, as the scan does not order tasks within a run.
        let bundle = scan_bundle();
        for (flow, playbooks) in super::super::service::provisioning_flows() {
            let played: Vec<TaskScan> = playbooks.iter().map(|p| bundle.played(p)).collect();
            let protected = played
                .iter()
                .position(TaskScan::protects_deploy_home)
                .unwrap_or_else(|| panic!("the {flow} never creates deploy's home in 0700"));
            if let Some(secret) = played.iter().position(|scan| scan.stores_podman_secret) {
                assert!(
                    protected < secret,
                    "the {flow} stores a Podman secret in {} before {} protects deploy's home",
                    playbooks[secret],
                    playbooks[protected]
                );
            }
        }
    }

    #[test]
    fn every_deploy_home_path_has_a_single_mode() {
        // Two tasks asserting different modes on one directory flip it on every
        // run, which breaks the change-free second re-provisioning pass.
        for (path, declarations) in scan_bundle().deploy_home_modes() {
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
        for (path, declarations) in scan_bundle().deploy_home_modes() {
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
