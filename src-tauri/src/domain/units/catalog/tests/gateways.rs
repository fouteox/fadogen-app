use super::*;

/// Every Unit of `spec`, rendered, each under its file name.
fn rendered(spec: &ProjectPodSpec) -> String {
    project_units(spec)
        .iter()
        .map(|unit| format!("# {}\n{}", unit.file_name(), unit.render()))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn a_host_that_serves_both_native_builds_keeps_the_pod_it_had() {
    // Typesense and Garage only become members where the platform has
    // no native build of them (ADR 0025). Under the facts of macOS the
    // pod of a project that uses both is, byte for byte, the one main
    // rendered before the members existed: two files, the shared
    // services joined on the gateway.
    let endpoint = SharedEndpoint {
        scheme: "http".into(),
        port: Some(3900),
        path: String::new(),
    };
    let using_both = ProjectPodSpec {
        typesense: true,
        s3_endpoint: Some(&endpoint),
        ..spec()
    };
    let main_rendering = r##"# fadogen-myapp.pod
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

# fadogen-myapp-php.container
[Unit]
Description=Fadogen project myapp PHP

[Container]
Image=docker.io/serversideup/php:8.4.28-frankenphp-v5.2.4
ContainerName=fadogen-myapp-php
Pod=fadogen-myapp.pod
Environment="APP_BASE_DIR=/Users/dev/My Projects/myapp"
Environment="CADDY_SERVER_ROOT=\"/Users/dev/My Projects/myapp/public\""
Environment=PHP_OPCACHE_ENABLE=1
Environment=PHP_OPCACHE_VALIDATE_TIMESTAMPS=1
Environment=PHP_OPCACHE_REVALIDATE_FREQ=0
Environment=TRUSTED_PROXY=fadogen
Environment=MAIL_HOST=host.containers.internal
Environment=MAILER_DSN=smtp://host.containers.internal:1025
Environment=TYPESENSE_HOST=host.containers.internal
Environment=AWS_ENDPOINT=http://host.containers.internal:3900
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
"##;
    assert_eq!(rendered(&using_both), main_rendering);
}

#[test]
fn php_member_joins_the_native_reverb_directly_on_the_host_gateway() {
    // From a pod the Proxy local's name resolves to nothing, and no
    // local CA is trusted: the member broadcasts to the native server
    // itself, in plain HTTP on its own port. The browser keeps reading
    // the proxied address from the `.env`, Vite running on the host
    // (ADR 0018).
    let reverb = SharedReverb {
        port: 8080,
        scheme: "http".into(),
    };
    let broadcasting = ProjectPodSpec {
        reverb: Some(&reverb),
        ..spec()
    };
    let unit = project_php(&broadcasting);
    for (key, value) in [
        ("REVERB_HOST", "host.containers.internal"),
        ("REVERB_PORT", "8080"),
        ("REVERB_SCHEME", "http"),
    ] {
        assert!(
            unit.environment
                .iter()
                .any(|env| env.key == key && env.value == value),
            "{key}"
        );
    }
    // The three credentials are constants of the single published
    // application and hold from the pod as from the host (issue #157):
    // only the address has to move.
    assert!(
        !unit
            .environment
            .iter()
            .any(|env| env.key.starts_with("REVERB_APP_"))
    );
}

#[test]
fn php_member_leaves_the_shared_services_to_the_env_without_a_measured_gateway() {
    // No bench, no address: the member gets no shared-service variable
    // at all rather than one pointing nowhere, and the project's own
    // .env decides (the Container mode does not run there anyway).
    let endpoint = SharedEndpoint {
        scheme: "http".into(),
        port: Some(3900),
        path: String::new(),
    };
    let reverb = SharedReverb {
        port: 8080,
        scheme: "http".into(),
    };
    let gatewayless = ProjectPodSpec {
        host: PodHost {
            gateway: None,
            ..spec().host
        },
        typesense: true,
        s3_endpoint: Some(&endpoint),
        reverb: Some(&reverb),
        ..spec()
    };
    let unit = project_php(&gatewayless);
    assert!(!unit.environment.iter().any(|env| {
        matches!(
            env.key.as_str(),
            "MAIL_HOST"
                | "MAILER_DSN"
                | "TYPESENSE_HOST"
                | "AWS_ENDPOINT"
                | "REVERB_HOST"
                | "REVERB_PORT"
                | "REVERB_SCHEME"
        )
    }));
}
