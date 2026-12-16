use super::*;

#[test]
fn project_php_container_renders_as_expected() {
    let unit = project_php(&spec());
    assert_eq!(unit.file_name(), "fadogen-myapp-php.container");
    // The project tree is bind mounted at its host path, vendor included,
    // and the webroot env var points inside it (ADR 0014). As a pod
    // member the container publishes no port and joins no network
    // (ADR 0013), and it starts without any watcher (ADR 0018). The
    // PHP_* variables mirror the native php.ini defaults (issue #56):
    // errors on screen like a dev machine, limits from PhpConfig.
    let expected = "\
[Unit]
Description=Fadogen project myapp PHP

[Container]
Image=docker.io/serversideup/php:8.4.28-frankenphp-v5.2.4
ContainerName=fadogen-myapp-php
Pod=fadogen-myapp.pod
Environment=\"APP_BASE_DIR=/Users/dev/My Projects/myapp\"
Environment=\"CADDY_SERVER_ROOT=\\\"/Users/dev/My Projects/myapp/public\\\"\"
Environment=PHP_OPCACHE_ENABLE=1
Environment=PHP_OPCACHE_VALIDATE_TIMESTAMPS=1
Environment=PHP_OPCACHE_REVALIDATE_FREQ=0
Environment=TRUSTED_PROXY=fadogen
Environment=MAIL_HOST=host.containers.internal
Environment=MAILER_DSN=smtp://host.containers.internal:1025
Environment=PHP_DISPLAY_ERRORS=On
Environment=PHP_ERROR_REPORTING=32767
Environment=PHP_UPLOAD_MAX_FILE_SIZE=64M
Environment=PHP_POST_MAX_SIZE=64M
Environment=PHP_MEMORY_LIMIT=256M
Volume=/Users/dev/My Projects/myapp:/Users/dev/My Projects/myapp
Secret=fadogen-trusted-proxies-61ef496f46f31eee,type=mount,target=/etc/frankenphp/trusted-proxy/fadogen.caddyfile

[Service]
Restart=always
TimeoutStartSec=90
";
    assert_eq!(unit.render(), expected);
}

#[test]
fn linux_changes_the_user_the_project_mount_and_the_gateway_of_the_php_member_alone() {
    // Rootless, the default user namespace sends uid 33 to a sub-uid
    // that cannot write into the project tree, while root of the
    // container is the host user (ADR 0014). With the relabeled mount of
    // the project and the address of the pasta mapping (ADR 0025), the
    // user is all the platform changes in the member.
    let render = |spec: &ProjectPodSpec| project_php(spec).render();
    let (macos, linux) = (render(&spec()), render(&linux_spec()));
    let added: Vec<&str> = linux
        .lines()
        .filter(|line| !macos.lines().any(|other| other == *line))
        .collect();
    assert_eq!(
        added,
        [
            "User=0:0",
            "Environment=MAIL_HOST=169.254.1.3",
            "Environment=MAILER_DSN=smtp://169.254.1.3:1025",
            "Volume=/Users/dev/My Projects/myapp:/Users/dev/My Projects/myapp:z"
        ]
    );
    assert!(!macos.contains("User="));
}

#[test]
fn linux_php_member_mounts_the_project_with_the_shared_relabel() {
    // Under SELinux the pod reads nothing of an unlabeled home
    // directory. The mount stays at the same path, and the Machine's
    // virtiofs mount takes no label (ADR 0014).
    let volume = |spec: &ProjectPodSpec| -> Vec<String> {
        project_php(spec)
            .render()
            .lines()
            .filter(|line| line.starts_with("Volume="))
            .map(str::to_owned)
            .collect()
    };
    assert_eq!(
        volume(&linux_spec()),
        ["Volume=/Users/dev/My Projects/myapp:/Users/dev/My Projects/myapp:z"]
    );
    assert_eq!(
        volume(&spec()),
        ["Volume=/Users/dev/My Projects/myapp:/Users/dev/My Projects/myapp"]
    );
}

#[test]
fn no_unit_ever_relabels_a_mount_private() {
    // `:Z` hands the tree to the last container that mounted it, and
    // several gestures mount the same project (ADR 0014). Every Unit,
    // both platforms, stateful members included.
    let database = mariadb();
    let cache = redis();
    let mut units = fadogen_units(&spec().host.network);
    for base in [spec(), linux_spec()] {
        let spec = ProjectPodSpec {
            database: Some(&database),
            cache: Some(&cache),
            ..base
        };
        units.extend(project_units(&spec));
    }
    for unit in units {
        let rendered = unit.render();
        for line in rendered.lines().filter(|line| line.starts_with("Volume=")) {
            // The last field is the option list unless it is the target,
            // an absolute path.
            let options = line
                .rsplit(':')
                .next()
                .filter(|last| !last.starts_with('/'))
                .unwrap_or_default();
            assert!(
                !options.split(',').any(|option| option == "Z"),
                "{}: {line}",
                unit.file_name()
            );
        }
    }
}

#[test]
fn linux_leaves_the_user_namespace_and_the_stateful_members_alone() {
    // `UserNS=keep-id` on the pod would run every member in uid 33, and
    // was set aside for it (ADR 0014): no Unit names a user namespace,
    // the pod differs from the macOS one by its network alone, and the
    // database and cache members render as they do on macOS, their named
    // volumes carrying no relabel.
    let database = mariadb();
    let cache = redis();
    let with_members = |base: ProjectPodSpec<'static>| ProjectPodSpec {
        database: Some(&database),
        cache: Some(&cache),
        ..base
    };
    let (macos, linux) = (with_members(spec()), with_members(linux_spec()));
    for unit in project_units(&linux) {
        assert!(!unit.render().contains("UserNS="), "{}", unit.file_name());
    }
    assert_eq!(
        project_pod(&linux).render(),
        project_pod(&macos).render().replace(
            "Network=fadogen.network",
            "Network=pasta:--map-host-loopback,169.254.1.3"
        )
    );
    let render = |(volume, member): (VolumeUnit, ContainerUnit)| (volume.render(), member.render());
    let linux_database = project_database(&linux).map(render).expect("a database");
    assert_eq!(
        Some(&linux_database),
        project_database(&macos).map(render).as_ref()
    );
    let linux_cache = project_cache(&linux).map(render).expect("a cache");
    assert_eq!(
        Some(&linux_cache),
        project_cache(&macos).map(render).as_ref()
    );
    assert!(!linux_database.1.contains("User="));
    assert!(!linux_cache.1.contains("User="));
}
