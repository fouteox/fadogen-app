use super::*;
use crate::domain::services::mode::env_services::{self, Dialect};

fn laravel(env: &str) -> DerivedServices {
    env_services::derive_services(env, Dialect::Laravel)
}

fn service(service_type: ServiceType, major: &str, port: u16) -> ServiceVersion {
    ServiceVersion::new(service_type, major, "0.0.0", "sha", port)
}

/// The versions a platform's metadata serves, as the JSON does:
/// `{ "mariadb": { "12": { ... } } }`.
fn metadata(served: &[(&str, &[&str])]) -> ServicesMetadata {
    served
        .iter()
        .map(|(service, majors)| {
            let versions = majors
                .iter()
                .map(|major| {
                    (
                        (*major).to_string(),
                        crate::domain::services::datastore::model::ServiceVersionMeta {
                            latest: format!("{major}.0.0"),
                            sha256: "sha".to_string(),
                            filename: format!("{service}-{major}.tar.gz"),
                            deprecation_date: None,
                            disable_date: None,
                        },
                    )
                })
                .collect();
            ((*service).to_string(), versions)
        })
        .collect()
}

/// What binaries.fadogen.app serves on macOS, trimmed to what a test
/// needs.
fn macos_metadata() -> ServicesMetadata {
    metadata(&[
        ("mariadb", &["10", "11", "12"]),
        ("mysql", &["8", "9"]),
        ("postgresql", &["16", "17", "18"]),
        ("redis", &["8"]),
        ("valkey", &["9"]),
    ])
}

/// What binaries.fadogen.app serves on Windows: a Redis built from a
/// community port, no Valkey at all.
fn windows_metadata() -> ServicesMetadata {
    metadata(&[
        ("mariadb", &["10", "11", "12"]),
        ("mysql", &["8", "9"]),
        ("postgresql", &["16", "17", "18"]),
        ("redis", &["8"]),
    ])
}

fn inputs<'a>(
    derived: &'a DerivedServices,
    metadata: &'a ServicesMetadata,
) -> NativePlanInputs<'a> {
    NativePlanInputs {
        derived,
        metadata,
        installed: &[],
        listening: const { &std::collections::BTreeSet::new() },
        neighbours: &[],
        deposited_database: None,
        deposited_cache: None,
        copy_due: CopyDue::default(),
        typesense_available: true,
        garage_available: true,
        php: PhpLine::Installed,
    }
}
mod cache;
mod consent;
mod database;
mod php;
mod platform;
mod writes;
