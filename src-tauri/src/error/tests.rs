use crate::domain::dns01::binding::Dns01Error;
use crate::domain::dns01::derivation::{Dns01Refusal, NsLookupError};
use crate::domain::dns01::provider::{DnsHost, UnservedReason};

fn serialized(error: Dns01Error) -> serde_json::Value {
    serde_json::to_value(super::AppError::from(error)).unwrap()
}

/// Each DNS-01 refusal is its own kind, so the site form states the rule
/// the link broke, with the arguments it needs.
#[test]
fn every_dns01_refusal_serializes_as_its_own_kind() {
    let zone = || "example.com".to_string();
    let servers = || vec!["a.ns.example".to_string(), "b.ns.example".to_string()];
    let cases = [
        (
            Dns01Error::Derivation(Dns01Refusal::UnservedHost {
                zone: zone(),
                host: DnsHost::Hetzner,
                reason: UnservedReason::NoZoneScopedToken,
            }),
            serde_json::json!({
                "kind": "dns01HostWithoutZoneToken",
                "message": "The zone {{zone}} is hosted by {{host}}, whose API tokens cover a whole project and cannot be limited to one zone",
                "args": {"zone": "example.com", "host": "Hetzner"}
            }),
        ),
        (
            Dns01Error::Derivation(Dns01Refusal::UnservedHost {
                zone: zone(),
                host: DnsHost::Bunny,
                reason: UnservedReason::NoModuleInImage,
            }),
            serde_json::json!({
                "kind": "dns01HostWithoutModule",
                "message": "The zone {{zone}} is hosted by {{host}}, for which the production proxy carries no DNS module",
                "args": {"zone": "example.com", "host": "Bunny"}
            }),
        ),
        (
            Dns01Error::Derivation(Dns01Refusal::UnknownHost {
                zone: zone(),
                nameservers: servers(),
            }),
            serde_json::json!({
                "kind": "dns01UnknownHost",
                "message": "The zone {{zone}} is served by unrecognized nameservers: {{nameservers}}",
                "args": {"zone": "example.com", "nameservers": "a.ns.example, b.ns.example"}
            }),
        ),
        (
            Dns01Error::Derivation(Dns01Refusal::MixedHosts {
                zone: zone(),
                nameservers: servers(),
            }),
            serde_json::json!({
                "kind": "dns01MixedHosts",
                "message": "The zone {{zone}} is served by nameservers of several hosts: {{nameservers}}",
                "args": {"zone": "example.com", "nameservers": "a.ns.example, b.ns.example"}
            }),
        ),
        (
            Dns01Error::Derivation(Dns01Refusal::ResolutionFailed {
                name: "app.example.com".into(),
                cause: NsLookupError::Timeout,
            }),
            serde_json::json!({
                "kind": "dns01ResolutionFailed",
                "message": "Resolving the nameservers of {{name}} failed: {{detail}}",
                "args": {"name": "app.example.com", "detail": "the DNS query timed out"}
            }),
        ),
        (
            Dns01Error::Derivation(Dns01Refusal::ZoneNotFound {
                hostname: "app.example.com".into(),
            }),
            serde_json::json!({
                "kind": "dns01ZoneNotFound",
                "message": "No zone carrying NS records was found for {{name}}",
                "args": {"name": "app.example.com"}
            }),
        ),
        (
            Dns01Error::TokenMissing {
                provider: "Cloudflare".into(),
                zone: zone(),
            },
            serde_json::json!({
                "kind": "dns01TokenMissing",
                "message": "This server holds no {{provider}} DNS-01 token for the zone {{zone}}; deposit one first",
                "args": {"provider": "Cloudflare", "zone": "example.com"}
            }),
        ),
        (
            Dns01Error::AcmeEmailMissing,
            serde_json::json!({
                "kind": "dns01AcmeEmailMissing",
                "message": "DNS-01 needs the ACME email, set it in the settings first",
                "args": {}
            }),
        ),
    ];
    for (error, expected) in cases {
        assert_eq!(serialized(error), expected);
    }
}

/// A Linux host without polkit gets a kind of its own, carrying the
/// gestures to run through sudo instead (issue #434).
#[test]
fn a_missing_pkexec_names_the_command_that_does_the_same() {
    let error = super::AppError::from(
        crate::domain::services::error::ServiceError::PkexecNotFound {
            command: "sudo cp 'a.crt' 'b.crt' && sudo update-ca-certificates".into(),
        },
    );
    assert_eq!(
        serde_json::to_value(error).unwrap(),
        serde_json::json!({
            "kind": "pkexecNotFound",
            "message": "pkexec was not found, so Fadogen cannot ask for the rights to trust its local certificate authority; install polkit, or run `{{command}}` yourself in a terminal",
            "args": {"command": "sudo cp 'a.crt' 'b.crt' && sudo update-ca-certificates"}
        })
    );
}

/// Each failure of the FrankenPHP installed on demand is a kind of its
/// own, with the PHP version it was for (issue #485).
#[test]
fn every_frankenphp_failure_serializes_as_its_own_kind() {
    use crate::domain::services::error::ServiceError;
    let cases = [
        (
            ServiceError::FrankenphpDownloadFailed {
                version: "8.5".into(),
                detail: "HTTP 503".into(),
            },
            serde_json::json!({
                "kind": "frankenphpDownloadFailed",
                "message": "The FrankenPHP of PHP {{version}} could not be downloaded: {{detail}}",
                "args": {"version": "8.5", "detail": "HTTP 503"}
            }),
        ),
        (
            ServiceError::FrankenphpDigestMismatch {
                version: "8.5".into(),
            },
            serde_json::json!({
                "kind": "frankenphpDigestMismatch",
                "message": "The FrankenPHP downloaded for PHP {{version}} does not match the digest of its catalogue, so it was not installed",
                "args": {"version": "8.5"}
            }),
        ),
    ];
    for (error, expected) in cases {
        assert_eq!(
            serde_json::to_value(super::AppError::from(error)).unwrap(),
            expected
        );
    }
}

/// The two refusals of a native Octane start are kinds of their own,
/// with the file or the project they name (issue #486).
#[test]
fn every_native_octane_failure_serializes_as_its_own_kind() {
    use crate::domain::services::error::ServiceError;
    let cases = [
        (
            ServiceError::OctaneCaddyfileUnusable {
                path: "/p/vendor/laravel/octane/src/Commands/stubs/Caddyfile".into(),
            },
            serde_json::json!({
                "kind": "octaneCaddyfileUnusable",
                "message": "The Caddyfile of Octane at {{path}} has no {$CADDY_GLOBAL_OPTIONS} line or no frankenphp block, so its server cannot be kept on the loopback",
                "args": {"path": "/p/vendor/laravel/octane/src/Commands/stubs/Caddyfile"}
            }),
        ),
        (
            ServiceError::NativeOctaneFailed {
                name: "shop".into(),
                detail: "exited with status 1".into(),
            },
            serde_json::json!({
                "kind": "nativeOctaneFailed",
                "message": "The Octane server of {{name}} did not start: {{detail}}",
                "args": {"name": "shop", "detail": "exited with status 1"}
            }),
        ),
    ];
    for (error, expected) in cases {
        assert_eq!(
            serde_json::to_value(super::AppError::from(error)).unwrap(),
            expected
        );
    }
}

/// The refusal of a copy over PostgreSQL extensions is a kind of its
/// own, so the way out it states is translated with the names it gives
/// (issue #309).
#[test]
fn a_copy_refused_over_extensions_names_the_project_and_each_extension() {
    let error = super::AppError::from(
        crate::domain::services::error::ServiceError::UntrustedPostgresExtensions {
            name: "shop".into(),
            extensions: vec!["adminpack".into(), "pg_stat_statements".into()],
        },
    );
    assert_eq!(
        serde_json::to_value(error).unwrap(),
        serde_json::json!({
            "kind": "untrustedPostgresExtensions",
            "message": "The data of {{name}} was not copied: its native database uses extensions only a superuser can create, {{extensions}}. Drop them from the native database, then relaunch the app or switch the project again",
            "args": {"name": "shop", "extensions": "adminpack, pg_stat_statements"}
        })
    );
}

/// End-to-end regression for the `serde_json::Value` recursion bug in
/// `specta-typescript` 0.0.12.
///
/// The built-in `Type` impl for `serde_json::Value` references itself
/// through `Vec<Value>` and `Map<String, Value>`, so any registered
/// field that ultimately resolves to `Value` stack-overflows the
/// bindings exporter at startup. Several of our types used to expose
/// `Value` directly (`AppError.args`, three `startup_error` fields, and
/// the `get_datastore_startup_errors` command return type), and the
/// previous, finer-grained `T::definition` test missed the command
/// return type because nothing in our code triggered its registration
/// outside the macro-generated builder.
///
/// Running the full `tauri_specta` export through
/// [`crate::app::build_specta_builder`] is what `tauri dev` does at
/// startup, so if the bug ever reappears in any registered type this
/// test will stack-overflow the same way the real app did.
#[test]
fn typescript_export_terminates() {
    let builder = crate::app::build_specta_builder();
    let tmp = tempfile::NamedTempFile::new().expect("create temp file");
    builder
        .export(specta_typescript::Typescript::default(), tmp.path())
        .expect("TypeScript export must succeed");
}

/// Each reason a Rust toolchain cannot build a project is its own kind, so
/// the interface says which version or tool is missing.
#[test]
fn every_rust_refusal_serializes_as_its_own_kind() {
    use crate::domain::projects::toolchains::RustStatus;
    let minimum = || "1.99".to_string();
    let cases = [
        (
            RustStatus::MissingXcodeTools,
            "rustMissingXcodeTools",
            serde_json::json!({}),
        ),
        (
            RustStatus::MissingCc,
            "rustMissingCc",
            serde_json::json!({}),
        ),
        (
            RustStatus::MissingMsvc,
            "rustMissingMsvc",
            serde_json::json!({}),
        ),
        (
            RustStatus::UpdateAvailable { minimum: minimum() },
            "rustOutdated",
            serde_json::json!({"minimum": "1.99"}),
        ),
        (
            RustStatus::SelectionRequired { minimum: minimum() },
            "rustSelectionRequired",
            serde_json::json!({"minimum": "1.99"}),
        ),
    ];
    for (status, kind, args) in cases {
        let error = super::AppError::from(status.ready().unwrap_err());
        let value = serde_json::to_value(error).unwrap();
        assert_eq!(value["kind"], kind);
        assert_eq!(value["args"], args, "{kind}");
    }
    assert!(RustStatus::Ready.ready().is_ok());
}
