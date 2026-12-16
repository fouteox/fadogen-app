use super::*;

#[test]
fn the_platform_decides_the_user_of_the_php_member() {
    // The member takes its user from the source the write probe reads,
    // keyed by the channel of the platform: root of the container on a
    // rootless Linux host, the image default in the Machine (ADR 0014).
    let pod = plain_pod("alpha");
    let linux = Platform {
        os: "linux",
        arch: "x86_64",
    };
    for platform in [linux, Platform::MACOS_ARM64] {
        let member = catalog::project_php(&pod.spec_on(platform));
        assert_eq!(
            member.user,
            php_member_user(platform.podman_channel()),
            "{platform:?}"
        );
    }
    let render = |platform| catalog::project_php(&pod.spec_on(platform)).render();
    assert!(render(linux).contains("\nUser=0:0\n"));
    assert!(!render(Platform::MACOS_ARM64).contains("User="));
}

#[tokio::test]
async fn the_platform_decides_the_name_of_the_project_mount() {
    // The member and the write probe mount the tree under the name the
    // platform gives it, read from one source, on both sides of the
    // volume: the host path where the path identity holds, the WSL
    // name in the Windows Machine, which Windows cannot tell from macOS
    // by its channel (ADR 0014).
    let windows = Platform {
        os: "windows",
        arch: "x86_64",
    };
    let linux = Platform {
        os: "linux",
        arch: "x86_64",
    };
    let windows_pod = ProjectPod {
        path: PathBuf::from(r"C:\Users\Zoé\My Projects\alpha"),
        mount: ProjectMount::resolve(
            windows,
            std::path::Path::new(r"C:\Users\Zoé\My Projects\alpha"),
            std::path::Path::new(r"C:\Users\Zoé\My Projects\alpha\public"),
        )
        .unwrap(),
        octane: true,
        ..plain_pod("alpha")
    };
    // Where the path identity holds, the name is the host path itself.
    let host = test_tree("/tmp/alpha");
    let host = host.to_str().expect("the fixture path is UTF-8");
    for (platform, pod, name) in [
        (windows, &windows_pod, "/mnt/c/Users/Zoé/My Projects/alpha"),
        (linux, &plain_pod("alpha"), host),
        (Platform::MACOS_ARM64, &plain_pod("alpha"), host),
    ] {
        assert_eq!(
            platform
                .machine_path(&pod.path)
                .expect("the tree has a name"),
            name,
            "{platform:?}"
        );
        let member = catalog::project_php(&pod.spec_on(platform));
        let mounts: Vec<_> = member
            .volumes
            .iter()
            .map(|mount| (mount.source.clone(), mount.target.clone()))
            .collect();
        assert_eq!(
            mounts,
            [(VolumeSource::HostPath(name.into()), name.to_string())],
            "{platform:?}"
        );
        let options = project_mount_relabel(platform.podman_channel())
            .map(|relabel| format!(":{relabel}"))
            .unwrap_or_default();
        assert_eq!(
            probe_volume_on(platform, pod).await,
            format!("{name}:{name}{options}"),
            "{platform:?}"
        );
    }
}

#[test]
fn windows_hands_its_member_every_path_under_the_machine_name() {
    // Inside the container the tree lives at its mount target, so the
    // base directory, the webroot and the Octane command follow the
    // name of the mount and never the Windows path.
    let windows = Platform {
        os: "windows",
        arch: "x86_64",
    };
    let pod = ProjectPod {
        path: PathBuf::from(r"D:\a\alpha"),
        mount: ProjectMount::resolve(
            windows,
            std::path::Path::new(r"D:\a\alpha"),
            std::path::Path::new(r"D:\a\alpha\public"),
        )
        .unwrap(),
        octane: true,
        ..plain_pod("alpha")
    };
    let rendered = catalog::project_php(&pod.spec_on(windows)).render();
    for line in [
        "\nVolume=/mnt/d/a/alpha:/mnt/d/a/alpha\n",
        "\nEnvironment=APP_BASE_DIR=/mnt/d/a/alpha\n",
        "/mnt/d/a/alpha/public",
        "/mnt/d/a/alpha/artisan octane:start",
    ] {
        assert!(rendered.contains(line), "{line}: {rendered}");
    }
    assert!(!rendered.contains("D:"), "{rendered}");
}

#[test]
fn a_tree_the_platform_cannot_name_refuses_the_resolution_of_its_pod() {
    // A project on a network share has no name inside the Windows
    // Machine: its pod refuses to resolve, by the named error, before
    // any Unit is composed. The same tree resolves where the path
    // identity holds.
    let windows = Platform {
        os: "windows",
        arch: "x86_64",
    };
    let share = Path::new(r"\\server\share\alpha");
    let refused = named_tree(windows, share).expect_err("a share has no name");
    assert!(
        matches!(
            &refused,
            ServiceError::UntranslatablePath { path, .. } if path == r"\\server\share\alpha"
        ),
        "{refused:?}"
    );
    let (path, _) = named_tree(windows, Path::new(r"D:\a\alpha")).expect("a drive path");
    assert_eq!(path, Path::new(r"D:\a\alpha"));
    named_tree(Platform::MACOS_ARM64, share).expect("named as it is");
}

#[test]
fn the_platform_decides_the_relabel_of_the_project_mount() {
    // The mount takes its relabel from the source the write probe
    // reads, keyed by the channel of the platform: shared on a Linux
    // host, where SELinux may guard the home directory, none through
    // the virtiofs mount of the Machine (ADR 0014).
    let pod = plain_pod("alpha");
    let linux = Platform {
        os: "linux",
        arch: "x86_64",
    };
    for platform in [linux, Platform::MACOS_ARM64] {
        let member = catalog::project_php(&pod.spec_on(platform));
        let relabels: Vec<_> = member.volumes.iter().map(|mount| mount.relabel).collect();
        assert_eq!(
            relabels,
            [project_mount_relabel(platform.podman_channel())],
            "{platform:?}"
        );
    }
}

#[test]
fn the_platform_decides_the_network_of_the_pod_and_the_gateway_of_its_member() {
    // On a Linux host the pod maps the host loopback with pasta and its
    // member is handed the mapped address, in the Machine the pod joins
    // the shared network and its member the name gvproxy resolves
    // (ADR 0025).
    let pod = plain_pod("alpha");
    let linux = Platform {
        os: "linux",
        arch: "x86_64",
    };
    for (platform, network, gateway) in [
        (
            linux,
            "\nNetwork=pasta:--map-host-loopback,169.254.1.3\n",
            "169.254.1.3",
        ),
        (
            Platform::MACOS_ARM64,
            "\nNetwork=fadogen.network\n",
            "host.containers.internal",
        ),
    ] {
        let spec = pod.spec_on(platform);
        let rendered = catalog::project_pod(&spec).render();
        assert!(rendered.contains(network), "{platform:?}: {rendered}");
        assert_eq!(rendered.matches("Network=").count(), 1, "{platform:?}");
        assert!(
            rendered.contains("\nPublishPort=127.0.0.1:20001:8080\n"),
            "{platform:?}: {rendered}"
        );
        let member = catalog::project_php(&spec);
        let value = |key: &str| {
            member
                .environment
                .iter()
                .find(|env| env.key == key)
                .map(|env| env.value.clone())
        };
        assert_eq!(value("MAIL_HOST").as_deref(), Some(gateway), "{platform:?}");
        assert_eq!(
            value("MAILER_DSN"),
            Some(format!("smtp://{gateway}:1025")),
            "{platform:?}"
        );
    }
}

#[test]
fn windows_hands_its_member_the_gateway_address_on_the_shared_network() {
    // The gateway of the platform and what the member receives are one
    // value: under user-mode networking `192.168.127.254` reaches the
    // Windows loopback, and `host.containers.internal` leads nowhere.
    // The pod stays on the shared network of the Machine, with no pasta
    // mapping (ADR 0025).
    let windows = Platform {
        os: "windows",
        arch: "x86_64",
    };
    let gateway = windows.host_gateway().expect("Windows has a gateway");
    assert_eq!(gateway, "192.168.127.254");
    let endpoint = catalog::SharedEndpoint {
        scheme: "http".into(),
        port: Some(3900),
        path: String::new(),
    };
    let pod = ProjectPod {
        // A tree the Windows platform can name: the member refuses any
        // other at the resolution of its pod.
        path: PathBuf::from(r"D:\a\alpha"),
        mount: ProjectMount::resolve(
            windows,
            std::path::Path::new(r"D:\a\alpha"),
            std::path::Path::new(r"D:\a\alpha\public"),
        )
        .unwrap(),
        typesense: true,
        typesense_member: None,
        s3_endpoint: Some(endpoint),
        garage_member: None,
        reverb: Some(catalog::SharedReverb {
            port: 8080,
            scheme: "http".into(),
        }),
        ..plain_pod("alpha")
    };
    let spec = pod.spec_on(windows);

    let rendered = catalog::project_pod(&spec).render();
    assert!(
        rendered.contains("\nNetwork=fadogen.network\n"),
        "{rendered}"
    );
    assert_eq!(rendered.matches("Network=").count(), 1);
    assert!(!rendered.contains("pasta"), "{rendered}");

    let member = catalog::project_php(&spec);
    let value = |key: &str| {
        member
            .environment
            .iter()
            .find(|env| env.key == key)
            .map(|env| env.value.clone())
    };
    for key in ["MAIL_HOST", "TYPESENSE_HOST", "REVERB_HOST"] {
        assert_eq!(value(key).as_deref(), Some(gateway), "{key}");
    }
    assert_eq!(value("MAILER_DSN"), Some(format!("smtp://{gateway}:1025")));
    assert_eq!(
        value("AWS_ENDPOINT"),
        Some(format!("http://{gateway}:3900"))
    );
    assert!(!member.render().contains("host.containers.internal"));
}
