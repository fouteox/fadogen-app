use super::*;

#[test]
fn php_ini_environment_derives_the_documented_image_variables() {
    // Every variable name is documented by the serversideup image; the
    // values come from the user's native settings: post_max_size synced
    // to upload_max_filesize like the native php.ini writer, errors on
    // screen with E_ALL (numeric, the image's documented format) like
    // the native dev defaults. Exactly these five, a native setting
    // without a documented image variable is never invented.
    let vars = php_ini_environment(&PhpConfig {
        upload_max_filesize: 128,
        memory_limit: 512,
    });
    let pairs: Vec<(&str, &str)> = vars
        .iter()
        .map(|var| (var.key.as_str(), var.value.as_str()))
        .collect();
    assert_eq!(
        pairs,
        [
            ("PHP_DISPLAY_ERRORS", "On"),
            ("PHP_ERROR_REPORTING", "32767"),
            ("PHP_UPLOAD_MAX_FILE_SIZE", "128M"),
            ("PHP_POST_MAX_SIZE", "128M"),
            ("PHP_MEMORY_LIMIT", "512M"),
        ]
    );
}

#[test]
fn php_member_carries_the_user_php_settings() {
    // A memory_limit raised in native mode must survive the switch to
    // container mode (issue #56): the member's Environment= carries the
    // user's values, not the image's production defaults.
    let mut spec = spec();
    spec.php_config = PhpConfig {
        upload_max_filesize: 128,
        memory_limit: 512,
    };
    let unit = project_php(&spec);
    let rendered = unit.render();
    for line in [
        "Environment=PHP_DISPLAY_ERRORS=On\n",
        "Environment=PHP_ERROR_REPORTING=32767\n",
        "Environment=PHP_UPLOAD_MAX_FILE_SIZE=128M\n",
        "Environment=PHP_POST_MAX_SIZE=128M\n",
        "Environment=PHP_MEMORY_LIMIT=512M\n",
    ] {
        assert!(rendered.contains(line), "missing {line:?} in:\n{rendered}");
    }
}

#[test]
fn project_pod_renders_as_expected() {
    let unit = project_pod(&spec());
    assert_eq!(unit.file_name(), "fadogen-myapp.pod");
    assert_eq!(unit.service_name(), "fadogen-myapp-pod.service");
    // The pod owns the network-facing directives of the whole project: it
    // joins `fadogen.network` (which isolates the pods from the user's
    // other containers) and publishes the
    // project's allocated port to FrankenPHP's HTTP port on the host
    // loopback only, HTTP across the boundary, never FastCGI (ADR 0014).
    // The spec is switched on, so the pod carries the [Install] section
    // that makes systemd bring it back at Machine boot (ADR 0017). The
    // leading comment pins the project's persistent identity into the
    // deposited file: a later project reusing the slug must never
    // inherit this file's desired state (review of PR #63).
    let expected = "\
# FadogenProject=a1b2c3d4
[Unit]
Description=Fadogen project myapp

[Pod]
PodName=fadogen-myapp
Network=fadogen.network
PublishPort=127.0.0.1:20001:8080

[Service]
TimeoutStartSec=90

[Install]
WantedBy=default.target
";
    assert_eq!(unit.render(), expected);
}

#[test]
fn project_pod_on_linux_carries_its_own_pasta_mapping() {
    // Podman refuses pasta beside a bridge, so the pod joins no network
    // Unit on a rootless Linux host: its `Network=` is the pasta mapping
    // of the host loopback, written as it is, and pasta itself listens
    // on the published port, on the host loopback only (ADR 0025).
    let expected = "\
# FadogenProject=a1b2c3d4
[Unit]
Description=Fadogen project myapp

[Pod]
PodName=fadogen-myapp
Network=pasta:--map-host-loopback,169.254.1.3
PublishPort=127.0.0.1:20001:8080

[Service]
TimeoutStartSec=90

[Install]
WantedBy=default.target
";
    assert_eq!(project_pod(&linux_spec()).render(), expected);
}

#[test]
fn php_member_on_linux_joins_every_shared_service_on_the_pasta_address() {
    // The address of the pasta mapping is the gateway the member is
    // given: Mailpit for Laravel and for Symfony, Typesense, Garage and
    // Reverb all move to it, each port left to the `.env` (ADR 0025).
    let endpoint = SharedEndpoint {
        scheme: "http".into(),
        port: Some(3900),
        path: String::new(),
    };
    let reverb = SharedReverb {
        port: 8080,
        scheme: "http".into(),
    };
    let spec = ProjectPodSpec {
        typesense: true,
        s3_endpoint: Some(&endpoint),
        reverb: Some(&reverb),
        ..linux_spec()
    };
    let unit = project_php(&spec);
    let value = |key: &str| {
        unit.environment
            .iter()
            .find(|env| env.key == key)
            .map(|env| env.value.as_str())
    };
    assert_eq!(value("MAIL_HOST"), Some("169.254.1.3"));
    assert_eq!(value("MAILER_DSN"), Some("smtp://169.254.1.3:1025"));
    assert_eq!(value("TYPESENSE_HOST"), Some("169.254.1.3"));
    assert_eq!(value("AWS_ENDPOINT"), Some("http://169.254.1.3:3900"));
    assert_eq!(value("REVERB_HOST"), Some("169.254.1.3"));
}

#[test]
fn php_member_on_windows_joins_every_shared_service_on_the_gateway_address() {
    // The member is given the address, never the name: Mailpit for
    // Laravel and for Symfony, Typesense, Garage and Reverb all move to
    // it, each port left to the `.env` (ADR 0025).
    let endpoint = SharedEndpoint {
        scheme: "http".into(),
        port: Some(3900),
        path: String::new(),
    };
    let reverb = SharedReverb {
        port: 8080,
        scheme: "http".into(),
    };
    let spec = ProjectPodSpec {
        typesense: true,
        s3_endpoint: Some(&endpoint),
        reverb: Some(&reverb),
        ..windows_spec()
    };
    let unit = project_php(&spec);
    let value = |key: &str| {
        unit.environment
            .iter()
            .find(|env| env.key == key)
            .map(|env| env.value.as_str())
    };
    assert_eq!(value("MAIL_HOST"), Some("192.168.127.254"));
    assert_eq!(value("MAILER_DSN"), Some("smtp://192.168.127.254:1025"));
    assert_eq!(value("TYPESENSE_HOST"), Some("192.168.127.254"));
    assert_eq!(value("AWS_ENDPOINT"), Some("http://192.168.127.254:3900"));
    assert_eq!(value("REVERB_HOST"), Some("192.168.127.254"));
    assert!(!unit.render().contains("host.containers.internal"));
}

#[test]
fn windows_changes_the_gateway_of_the_php_member_alone() {
    // Windows runs the Machine like macOS: the pod file is the same,
    // on the shared network and with no pasta mapping, and the member
    // differs by the lines that carry the gateway (ADR 0025).
    assert_eq!(
        project_pod(&windows_spec()).render(),
        project_pod(&spec()).render()
    );
    let render = |spec: &ProjectPodSpec| project_php(spec).render();
    let (macos, windows) = (render(&spec()), render(&windows_spec()));
    let added: Vec<&str> = windows
        .lines()
        .filter(|line| !macos.lines().any(|other| other == *line))
        .collect();
    assert_eq!(
        added,
        [
            "Environment=MAIL_HOST=192.168.127.254",
            "Environment=MAILER_DSN=smtp://192.168.127.254:1025",
        ]
    );
    assert_eq!(windows.lines().count(), macos.lines().count());
}
