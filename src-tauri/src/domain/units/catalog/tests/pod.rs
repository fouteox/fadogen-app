use super::*;

#[test]
fn switched_off_project_pod_renders_without_install_section() {
    // Quadlet-generated services cannot be enabled through systemctl
    // ("transient or generated"): the presence of [Install] in the
    // deposited file IS the desired state, re-applied by the generator at
    // every daemon-reload. A pod emitted with [Install] unconditionally
    // would switch every project back on at each redeposit, including
    // watcher-detected projects born off (ADR 0017).
    let mut spec = spec();
    spec.enabled = false;
    // Full-file assertion: switching off must strip [Install] and
    // nothing else, the pod keeps its identity line, its network, its
    // published port and its start bound.
    assert_eq!(
        project_pod(&spec).render(),
        "# FadogenProject=a1b2c3d4\n[Unit]\nDescription=Fadogen project myapp\n\n[Pod]\nPodName=fadogen-myapp\nNetwork=fadogen.network\nPublishPort=127.0.0.1:20001:8080\n\n[Service]\nTimeoutStartSec=90\n"
    );
}

#[test]
#[should_panic(expected = "shell-safe")]
fn hostile_project_slug_is_rejected_by_the_pod_constructor() {
    // Unit names end up on remote shell command lines (`systemctl`,
    // `rm -f`) re-split by `podman machine ssh`: only `[a-z0-9-]` slugs
    // may reach the emitter, in every build.
    let mut spec = spec();
    spec.slug = "my app; rm -rf /";
    project_pod(&spec);
}

#[test]
#[should_panic(expected = "shell-safe")]
fn hostile_project_slug_is_rejected_by_the_member_constructor() {
    let mut spec = spec();
    spec.slug = "my app; rm -rf /";
    project_php(&spec);
}

#[test]
fn member_references_exactly_the_pod_unit_it_belongs_to() {
    // The Pod= reference and the pod file derive from the same helper;
    // this pins that they can never drift apart.
    let spec = spec();
    let pod = project_pod(&spec);
    let member = project_php(&spec);
    assert_eq!(member.pod.as_deref(), Some(pod.name.as_str()));
}

#[test]
fn project_php_renders_the_resolved_webroot_with_literal_quotes() {
    for path in ["/Users/dev/myapp", "/Users/dev/My Projects/myapp"] {
        // Joined as text: a host path never reaches the Engine with a
        // backslash, which `Path::join` would put here on Windows.
        let public = format!("{path}/public");
        for webroot in [path, public.as_str()] {
            let spec = ProjectPodSpec {
                path,
                webroot,
                ..spec()
            };
            let rendered = project_php(&spec).render();
            assert!(rendered.contains(&format!(
                "Environment=\"CADDY_SERVER_ROOT=\\\"{}\\\"\"\n",
                webroot
            )));
        }
    }
}

#[test]
fn php_member_routes_mail_to_the_native_mailpit_through_the_host_gateway() {
    // Mailpit is native only (ADR 0025): the member reaches it on the
    // host loopback through the gateway, Laravel by MAIL_HOST and
    // Symfony by MAILER_DSN.
    for octane in [false, true] {
        let spec = ProjectPodSpec { octane, ..spec() };
        let unit = project_php(&spec);
        assert!(
            unit.environment
                .iter()
                .any(|env| env.key == "MAIL_HOST" && env.value == "host.containers.internal")
        );
        assert!(unit.environment.iter().any(|env| {
            env.key == "MAILER_DSN" && env.value == "smtp://host.containers.internal:1025"
        }));
    }
}

#[test]
fn php_member_reaches_the_native_typesense_through_the_host_gateway() {
    // Typesense stays native in either mode (ADR 0025), so only its
    // host moves: the .env's TYPESENSE_PORT already names the port the
    // native service listens on.
    let indexing = ProjectPodSpec {
        typesense: true,
        ..spec()
    };
    let unit = project_php(&indexing);
    assert!(
        unit.environment
            .iter()
            .any(|env| env.key == "TYPESENSE_HOST" && env.value == "host.containers.internal")
    );
    assert!(
        !unit
            .environment
            .iter()
            .any(|env| env.key == "TYPESENSE_PORT")
    );
    // A project that indexes elsewhere keeps its own host.
    let unit = project_php(&spec());
    assert!(
        !unit
            .environment
            .iter()
            .any(|env| env.key == "TYPESENSE_HOST")
    );
}

#[test]
fn php_member_reaches_the_native_garage_through_the_host_gateway() {
    // The `.env` points AWS_ENDPOINT at the host loopback, which from
    // inside the pod is the pod itself: the endpoint is rebuilt on the
    // gateway, its port and path untouched.
    let endpoint = SharedEndpoint {
        scheme: "http".into(),
        port: Some(3900),
        path: String::new(),
    };
    let storing = ProjectPodSpec {
        s3_endpoint: Some(&endpoint),
        ..spec()
    };
    let unit = project_php(&storing);
    assert!(unit.environment.iter().any(|env| {
        env.key == "AWS_ENDPOINT" && env.value == "http://host.containers.internal:3900"
    }));
    assert!(
        !project_php(&spec())
            .environment
            .iter()
            .any(|env| env.key == "AWS_ENDPOINT")
    );
}
