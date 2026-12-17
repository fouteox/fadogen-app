use super::super::*;

#[test]
fn a_fadogen_generated_scout_env_derives_the_native_typesense() {
    // The exact keys `scout_env_values` writes for a Scout project.
    let env = "\
SCOUT_DRIVER=typesense
SCOUT_PREFIX=myapp_
SCOUT_QUEUE=false
TYPESENSE_API_KEY=fadogen-local-key
TYPESENSE_HOST=127.0.0.1
TYPESENSE_PORT=8108
TYPESENSE_PROTOCOL=http
";
    let shared = derive_services(env, Dialect::Laravel).shared;
    assert!(shared.typesense);
    // What a Typesense member would listen on (ADR 0025).
    assert_eq!(shared.typesense_port, Some(8108));
}

#[test]
fn a_fadogen_generated_s3_env_derives_the_native_garage() {
    // The exact keys `s3_env_values` writes: the endpoint is the native
    // Garage on loopback, addressed path-style since Garage declares no
    // root_domain.
    let env = "\
FILESYSTEM_DISK=s3
AWS_ACCESS_KEY_ID=GKfadogen
AWS_SECRET_ACCESS_KEY=fadogensecret
AWS_DEFAULT_REGION=garage
AWS_BUCKET=myapp
AWS_ENDPOINT=http://127.0.0.1:3900
AWS_USE_PATH_STYLE_ENDPOINT=true
";
    let shared = derive_services(env, Dialect::Laravel).shared;
    assert_eq!(
        shared.s3_endpoint,
        Some(SharedEndpoint {
            scheme: "http".into(),
            port: Some(3900),
            path: String::new(),
        })
    );
    // What a Garage member would be initialized with (ADR 0025).
    assert_eq!(shared.s3_bucket.as_deref(), Some("myapp"));
}

#[test]
fn a_remote_or_unused_typesense_is_left_to_the_env() {
    // Scout only talks to Typesense when it is the driver, and a
    // project indexing on a remote one is reached from the pod as it is.
    for env in [
        "SCOUT_DRIVER=typesense\nTYPESENSE_HOST=search.example.com\n",
        "SCOUT_DRIVER=database\nTYPESENSE_HOST=127.0.0.1\n",
        "TYPESENSE_HOST=127.0.0.1\n",
    ] {
        assert!(
            !derive_services(env, Dialect::Laravel).shared.typesense,
            "{env}"
        );
    }
}

#[test]
fn a_fadogen_generated_reverb_env_derives_the_proxied_native_reverb() {
    // The exact keys `reverb_env_values` writes: the address is the
    // Proxy local's, the one name a browser can open a TLS WebSocket
    // on. From inside a pod it resolves to nothing.
    let env = "\
BROADCAST_CONNECTION=reverb
REVERB_APP_ID=1001
REVERB_APP_KEY=laravel-fadogen
REVERB_APP_SECRET=secret
REVERB_HOST=reverb.dev.localhost
REVERB_PORT=443
REVERB_SCHEME=https
";
    assert_eq!(
        derive_services(env, Dialect::Laravel).shared.reverb,
        Some(DerivedReverb::ProxyHost)
    );
}

#[test]
fn a_reverb_host_on_the_loopback_keeps_the_env_port_and_scheme() {
    // A project Fadogen did not generate can address the native Reverb
    // straight on its port: only the host moves.
    let env = "REVERB_HOST=127.0.0.1\nREVERB_PORT=8080\nREVERB_SCHEME=http\n";
    assert_eq!(
        derive_services(env, Dialect::Laravel).shared.reverb,
        Some(DerivedReverb::Loopback(SharedReverb {
            port: 8080,
            scheme: "http".into(),
        }))
    );
    // Laravel's own config/broadcasting.php defaults when the keys are
    // omitted, so the pinned member matches what the app would read.
    assert_eq!(
        derive_services("REVERB_HOST=localhost\n", Dialect::Laravel)
            .shared
            .reverb,
        Some(DerivedReverb::Loopback(SharedReverb {
            port: 443,
            scheme: "https".into(),
        }))
    );
}

#[test]
fn a_reverb_host_elsewhere_is_left_to_the_env() {
    // A project broadcasting through a Reverb of its own, or through
    // Pusher, is reached from the pod as the .env writes it.
    let env = "REVERB_HOST=ws.example.com\nREVERB_PORT=443\n";
    assert_eq!(derive_services(env, Dialect::Laravel).shared.reverb, None);
    assert_eq!(
        derive_services("BROADCAST_CONNECTION=log\n", Dialect::Laravel)
            .shared
            .reverb,
        None
    );
}

#[test]
fn an_s3_endpoint_off_the_loopback_is_left_to_the_env() {
    // A project storing on a real S3 carries an endpoint too: the pod
    // reaches it exactly as the .env writes it.
    let env = "AWS_ENDPOINT=https://s3.eu-west-3.amazonaws.com\n";
    assert_eq!(
        derive_services(env, Dialect::Laravel).shared.s3_endpoint,
        None
    );
}

#[test]
fn only_a_port_may_follow_a_bracketed_loopback_address() {
    for suffix in ["", ":9000", ".example.org", "extra:9000", ":bad"] {
        let env = format!("AWS_ENDPOINT=http://[::1]{suffix}");
        let endpoint = derive_services(&env, Dialect::Laravel).shared.s3_endpoint;
        assert_eq!(endpoint.is_some(), matches!(suffix, "" | ":9000"), "{env}");
    }
}
