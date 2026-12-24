use super::*;

#[test]
fn one_pass_renders_a_native_project_to_fpm_and_a_container_one_to_its_pod() {
    // The two modes run side by side (ADR 0025): the same reconciliation
    // pass writes a `php_fastcgi` block for a native project and a
    // `reverse_proxy` one for a container project.
    let native = project("myapp", "/Users/dev/projects/myapp", DevMode::Native);
    let mut containerized = project("other", "/Users/dev/projects/other", DevMode::Container);
    containerized.id = "p2".into();

    let (_ref_dir, targets) = targets_with_state(&[("other", "p2", true)]);

    let native_content = project_caddyfile_content(&native, &targets)
        .unwrap()
        .expect("native content");
    assert!(native_content.contains("php_fastcgi"));
    assert!(!native_content.contains("reverse_proxy"));

    let container_content = project_caddyfile_content(&containerized, &targets)
        .unwrap()
        .expect("container content");
    assert!(container_content.contains("reverse_proxy 127.0.0.1:20001"));
    assert!(!container_content.contains("php_fastcgi"));
}

#[test]
fn native_laravel_servers_route_domain_and_tunnel_to_the_same_loopback_port() {
    paths::init_test_app_data_dir(tempfile::tempdir().unwrap().keep());
    let (_ref, targets) = targets_with_state(&[]);
    for kind in [ProjectServer::LaravelRust, ProjectServer::LaravelGo] {
        let mut app = project("shop", "/projects/shop", DevMode::Native);
        app.server = kind;
        app.process_port = Some(22451);
        for site in [
            project_caddyfile_content(&app, &targets).unwrap().unwrap(),
            tunnel_caddyfile_content(&app, "shop.example.com", None, "8.4").unwrap(),
        ] {
            assert!(site.contains("reverse_proxy 127.0.0.1:22451"), "{site}");
            assert!(!site.contains("php_fastcgi"), "{site}");
        }
    }
}

#[test]
fn only_the_local_domain_announces_localhost() {
    // A visitor of the tunnel would look for the site on their own machine.
    paths::init_test_app_data_dir(tempfile::tempdir().unwrap().keep());
    let (_ref, targets) = targets_with_state(&[]);
    let php = project("shop", "/projects/shop", DevMode::Native);
    let mut rust = project("shop", "/projects/shop", DevMode::Native);
    rust.server = ProjectServer::LaravelRust;
    rust.process_port = Some(22451);
    for app in [php, rust] {
        let local = project_caddyfile_content(&app, &targets).unwrap().unwrap();
        assert!(local.contains("Alt-Svc `h3=\"localhost:443\""), "{local}");
        let tunnel = tunnel_caddyfile_content(&app, "shop.example.com", None, "8.4").unwrap();
        assert!(!tunnel.contains("Alt-Svc"), "{tunnel}");
    }
}

#[test]
fn a_native_octane_project_is_proxied_to_its_own_server() {
    // ADR 0028: Octane on, in the Native mode, with the ports of a first
    // native start, the project's own FrankenPHP serves it.
    let mut octane = project("shop", "/Users/dev/projects/shop", DevMode::Native);
    octane.octane = true;
    octane.octane_port = Some(20010);
    octane.octane_admin_port = Some(20011);
    let (_ref_dir, targets) = targets_with_state(&[]);

    let content = project_caddyfile_content(&octane, &targets)
        .unwrap()
        .expect("native content");
    assert!(
        content.contains("reverse_proxy 127.0.0.1:20010"),
        "{content}"
    );
    assert!(!content.contains("php_fastcgi"));
    // The admin API is never proxied.
    assert!(!content.contains("20011"));

    // Octane off, or no ports yet: the PHP-FPM of its version, as before.
    let mut off = octane.clone();
    off.octane = false;
    let mut unallocated = octane.clone();
    unallocated.octane_port = None;
    for native in [off, unallocated] {
        let content = project_caddyfile_content(&native, &targets)
            .unwrap()
            .unwrap();
        assert!(content.contains("php_fastcgi"), "{content}");
        assert!(!content.contains("reverse_proxy"), "{content}");
    }

    // In the Container mode the pod serves it, whatever its Octane ports.
    let mut container = octane.clone();
    container.mode = DevMode::Container;
    let (_ref_dir, targets) = targets_with_state(&[("shop", "p1", true)]);
    let content = project_caddyfile_content(&container, &targets)
        .unwrap()
        .unwrap();
    assert!(
        content.contains("reverse_proxy 127.0.0.1:20001"),
        "{content}"
    );
}

#[test]
fn a_native_project_serves_the_same_site_on_its_domain_and_its_tunnel() {
    // The tunnel publishes the project to the internet, so it must never
    // serve more than the local domain does: both render one body, whose
    // behavior native_site_tests.rs qualifies against a real Caddy.
    let native = project("shop", "/Users/dev/projects/shop", DevMode::Native);
    let body = native_php_site_body(
        &native.path,
        &crate::domain::services::php::service::fpm_address("8.4").unwrap(),
    );
    let domain = generate_project_caddyfile_content(&native, "8.4").unwrap();
    let tunnel = tunnel_caddyfile_content(&native, "shop.example.com", None, "8.4").unwrap();
    assert!(domain.contains(&body), "{domain}");
    assert!(tunnel.contains(body.trim_start()), "{tunnel}");
    // No fallback onto the project root for a project with a public/.
    assert!(!body.contains("try_files"), "{body}");
    assert!(body.contains("@public file /public/index.php"), "{body}");
}

#[test]
fn a_tunnel_serves_a_native_octane_project_through_its_server() {
    let mut octane = project("shop", "/Users/dev/projects/shop", DevMode::Native);
    let classic = tunnel_caddyfile_content(&octane, "shop.example.com", None, "8.4").unwrap();
    assert!(classic.contains("php_fastcgi"), "{classic}");
    assert!(
        classic.contains("root * `/Users/dev/projects/shop`"),
        "{classic}"
    );

    octane.octane = true;
    octane.octane_port = Some(20010);
    let served =
        tunnel_caddyfile_content(&octane, "shop.example.com", Some("$2a$hash"), "8.4").unwrap();
    assert_eq!(
        served,
        "# Tunnel proxy for project: shop\n# Auto-generated by Fadogen - do not edit\n\n\
             https://shop.example.com {\n    @elsewhere not remote_ip 127.0.0.0/8 ::1\n    abort @elsewhere\n\
             \x20   tls internal\n    basicauth {\n        user $2a$hash\n    }\n\
             \x20   reverse_proxy 127.0.0.1:20010\n}\n"
    );
}

/// Proxy targets over a temp reference dir holding a pod file per
/// `(slug, project id, enabled)`, each recorded under its project's
/// identity (`# FadogenProject=<id>`).
fn targets_with_state(pods: &[(&str, &str, bool)]) -> (tempfile::TempDir, ProjectProxyTargets) {
    let dir = tempfile::tempdir().unwrap();
    for (slug, project_id, enabled) in pods {
        let install = if *enabled {
            "\n[Install]\nWantedBy=default.target\n"
        } else {
            ""
        };
        std::fs::write(
            dir.path().join(format!("fadogen-{slug}.pod")),
            format!("# FadogenProject={project_id}\n[Pod]\nPodName=fadogen-{slug}\n{install}"),
        )
        .unwrap();
    }
    let targets = ProjectProxyTargets {
        default_php_version: "8.4".into(),
        reference_dir: dir.path().to_path_buf(),
    };
    (dir, targets)
}

#[test]
fn a_container_project_gets_no_file_while_its_pod_is_switched_off() {
    // A switched-off pod is stopped: proxying to its port would trade
    // the 404 fallback for a 502.
    let project = project("myapp", "/Users/dev/projects/myapp", DevMode::Container);
    let (_ref_dir, targets) = targets_with_state(&[("myapp", "p1", false)]);
    let content = project_caddyfile_content(&project, &targets).unwrap();
    assert_eq!(content, None);
}

#[test]
fn a_container_project_gets_no_file_without_a_published_port() {
    // A project that never went through a switch has no pod and no port:
    // no Caddyfile at all, so its hostname falls back to the 404 page
    // instead of proxying into the void.
    let mut project = project("myapp", "/Users/dev/projects/myapp", DevMode::Container);
    project.container_port = None;

    let (_ref_dir, targets) = targets_with_state(&[("myapp", "p1", true)]);
    let content = project_caddyfile_content(&project, &targets).unwrap();
    assert_eq!(content, None);
}

fn project(name: &str, path: &str, mode: DevMode) -> Project {
    Project {
        id: "p1".into(),
        path: path.into(),
        name: name.into(),
        local_url: format!("https://{}.dev.localhost", sanitize_hostname(name)),
        php_version: VERSION_DEFAULT.into(),
        watched_directory_id: None,
        mode,
        mode_notice_acknowledged: false,
        container_born_on: false,
        octane: false,
        sharing_password: None,
        sharing_password_hash: None,
        container_port: Some(20001),
        octane_port: None,
        octane_admin_port: None,
        process_port: None,
        manual_port: None,
        server: crate::domain::projects::server::ProjectServer::Php,
        created_at: String::new(),
        updated_at: String::new(),
    }
}

#[test]
fn container_project_caddyfile_is_a_pure_reverse_proxy() {
    // ADR 0014: the web tier lives in the pod, the Proxy local only
    // reverse proxies HTTP to the pod's published loopback port. No
    // php_fastcgi, no file_server, no root, and no Vite/HMR handling:
    // HMR never traverses the domain (ADR 0018).
    let project = project("My App", "/Users/dev/My Projects/myapp", DevMode::Container);
    let content = generate_container_project_caddyfile_content(&project, 20001);
    let expected = "\
# Project: My App
# Auto-generated by Fadogen

https://my-app.dev.localhost {
    @elsewhere not remote_ip 127.0.0.0/8 ::1
    abort @elsewhere
    tls {
        issuer internal {
            ca local
        }
    }
    header Alt-Svc `h3=\"localhost:443\"; ma=2592000; persist=1`
    reverse_proxy 127.0.0.1:20001
}
";
    assert_eq!(content, expected);
}

#[test]
fn a_malformed_url_cannot_supply_a_file_name_or_a_caddy_directive() {
    let mut shop = project("Shop", "/projects/shop", DevMode::Native);
    for invalid in ["other.tunnel", "other\\shop", "shop\nother"] {
        shop.local_url = format!("https://{invalid}.dev.localhost");
        assert_eq!(project_hostname_slug(&shop), "shop");
    }
    shop.local_url = "https://shop-2.dev.localhost/".into();
    assert_eq!(project_hostname_slug(&shop), "shop-2");
}
