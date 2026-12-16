//! What a project needs before it comes back to the Native mode (ADR 0025).
//!
//! A project that runs in a pod carries its PHP line, its database and its
//! cache there. Coming back native needs a native PHP-FPM of that line, and
//! the same engine at the same major, listening where the project's `.env`
//! says, the rule of same version that lets the logical copy cross. This
//! module answers what is missing, from the metadata the current platform
//! serves, and never from its name: a case fires where the metadata has no
//! entry.
//!
//! The answer is a plan the developer validates: nothing installs and
//! nothing is written to the `.env` without it.

use std::collections::HashMap;
use std::path::Path;

use serde::Serialize;

use crate::domain::projects::generation::env_editor::update_existing_env_values;
use crate::domain::projects::model::VERSION_DEFAULT;
use crate::domain::services::datastore::model::{ServiceType, ServiceVersion, ServicesMetadata};
use crate::domain::services::datastore::ports::next_free_port;
use crate::domain::services::error::{Result, ServiceError};
use crate::domain::services::mode::copy_due::CopyDue;
use crate::domain::services::mode::env_services::{DerivedServices, PortKey};
use crate::domain::services::mode::native_link;
use crate::domain::services::php::model::{PhpVersionMeta, serves_install};
use crate::domain::units::catalog::{CacheEngine, CachePrefixes, DatabaseEngine};

/// Everything the plan is computed from, read once by the command layer:
/// the project's `.env` derivation, the installed native services, the
/// database and cache members already deposited, and what the current
/// platform's metadata offers. Pure input, the plan itself reaches
/// nothing.
pub struct NativePlanInputs<'a> {
    /// The stateful services the project's `.env` asks for.
    pub derived: &'a DerivedServices,
    /// Every installed native service, one row per engine and major.
    pub installed: &'a [ServiceVersion],
    /// The engine and major the project's deposited database member records
    /// (ADR 0017). That member holds the data, so it, not an instance that
    /// happens to listen on the `.env` port, is the major the project comes
    /// back on: the copy only crosses between the same version (ADR 0025).
    pub deposited_database: Option<(DatabaseEngine, String)>,
    /// The engine and major the project's deposited cache member records
    /// (ADR 0017), which settles the flavour its `.env` cannot name.
    pub deposited_cache: Option<(CacheEngine, String)>,
    /// The members a failed entry left owed the project's data.
    pub copy_due: CopyDue,
    /// The database and cache versions the current platform's metadata
    /// serves.
    pub metadata: &'a ServicesMetadata,
    /// Whether this platform's metadata offers a Typesense binary. Read by
    /// the command layer, which has just fetched the datastore metadata
    /// over the same network: a failure there is what says the platform
    /// serves none.
    pub typesense_available: bool,
    /// Whether this platform's metadata offers a Garage binary.
    pub garage_available: bool,
    /// The project's PHP line against the native builds.
    pub php: PhpLine<'a>,
}

/// The project's PHP line, as the plan reads it. The project renders to the
/// PHP-FPM of its version the moment it comes back, so that version has to
/// be installed natively first, and a platform whose metadata serves no
/// build of it cannot take the project back at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhpLine<'a> {
    /// The project follows the default native version, installed by
    /// definition, or its own version is installed natively.
    Installed,
    /// No native build of the version is installed, and this platform's
    /// metadata serves one.
    Served(&'a str),
    /// No native build of the version is installed, and this platform's
    /// metadata does not list it.
    Unserved(&'a str),
    /// No native build of the version is installed, and this platform's
    /// metadata lists it past its end of life, which no install takes.
    EndOfLife(&'a str),
}

impl<'a> PhpLine<'a> {
    /// Whether the project's `version` needs nothing installed: the default
    /// native version, or one `is_installed` finds. Asked first, so a
    /// project that needs nothing never waits on the PHP metadata.
    pub fn is_installed(version: &str, is_installed: impl FnOnce(&str) -> bool) -> bool {
        version == VERSION_DEFAULT || is_installed(version)
    }

    /// The line of a `version` no native build of is installed, from the PHP
    /// metadata of the current platform: its entries say what is served,
    /// never the platform's name, and an entry past its end of life serves
    /// no install.
    pub fn missing(version: &'a str, metadata: &HashMap<String, PhpVersionMeta>) -> Self {
        if serves_install(metadata, version) {
            Self::Served(version)
        } else if metadata.contains_key(version) {
            Self::EndOfLife(version)
        } else {
            Self::Unserved(version)
        }
    }
}

/// A service shared by every project, native in both modes where a binary
/// exists for the platform (ADR 0025).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum SharedService {
    Typesense,
    Garage,
}

/// One native service the plan installs, on the port it settles.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct NativeInstall {
    pub service_type: ServiceType,
    pub major: String,
    pub port: u16,
}

/// One `.env` key the plan rewrites, so the project addresses the native
/// instance it comes back to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct EnvWrite {
    pub key: String,
    pub value: String,
    /// The port the member moves to: the sentence the developer reads names
    /// it, the key and the value being the mechanics.
    pub port: u16,
}

/// What a project loses by coming back native on this platform. Every case
/// fires where the metadata has no entry, never on the platform's name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum NativePlanWarning {
    /// The redis-protocol member the pod runs is not the one the project
    /// comes back to, another engine, another major, or both: the keys of
    /// its cache stay in the pod's volume, a copy only crossing between the
    /// same version (ADR 0025).
    ///
    /// The platform having no binary for the pod's engine is what leads
    /// here: the member's own engine and major are otherwise what the
    /// project comes back on, installed beside whatever already listens on
    /// the `.env` port.
    CacheNotCopied {
        pod_service: ServiceType,
        pod_major: String,
        native_service: ServiceType,
        native_major: String,
    },
    /// The major the project's member runs has no binary on this platform:
    /// it comes back on the highest one served, `None` when the platform
    /// serves that engine no binary at all, in which case nothing is
    /// installed. The rule of same version no longer holds either way, so
    /// the member's data stays in the pod.
    MemberMajorUnavailable {
        service: ServiceType,
        major: String,
        fallback: Option<String>,
    },
    /// Nothing says which keys of an instance every project shares belong
    /// to this one: a Symfony project, which names its cache pools and its
    /// Messenger streams itself, or a Laravel project whose connection
    /// prefix is emptied on purpose. Its keys stay on the side they are
    /// already on, whichever way it is going (ADR 0025).
    CachePrefixesUnknown,
    /// A shared service the project uses has no binary on this platform: it
    /// runs as a member of the pod there, and does not come back native.
    /// This warns without blocking, the project itself still switches.
    SharedServiceUnavailable { service: SharedService },
    /// The entry into the Container mode failed before this member received
    /// the project's data, and no gesture has filled it since: the native
    /// instance is still the only truth, so the project comes back without
    /// a copy of this member. What the pod may have written into the empty
    /// member meanwhile stays in its volume (ADR 0025).
    MemberNeverFilled { service: ServiceType },
    /// The member comes back on a port the `.env` cannot be moved to: a
    /// Messenger transport DSN carries it, and rebuilding that DSN would
    /// drop the stream name and the transport options this app does not
    /// read. The developer moves it by hand.
    PortNotWritable { service: ServiceType, port: u16 },
}

/// The native builds this platform's metadata serves for the services it
/// may lack, the facts a project's entry into the Container mode announces
/// before any project exists to plan for: a creation form has no snapshot,
/// only choices. Read the way [`build_plan`] reads them, so a build missing
/// here is a warning there (ADR 0025).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct NativeBuilds {
    pub valkey: bool,
    pub typesense: bool,
    pub garage: bool,
}

impl NativeBuilds {
    /// What a read that asked nothing answers: an open question is not a
    /// missing build. The launch pass and the bulk reconciliation resolve
    /// their pods under it, so neither ever waits on the network, and a
    /// member already deposited stays whatever it says (ADR 0025).
    pub fn all_served() -> Self {
        Self {
            valkey: true,
            typesense: true,
            garage: true,
        }
    }

    /// `typesense_available` and `garage_available` are the command layer's
    /// probes, the ones [`NativePlanInputs`] carries.
    pub fn read(
        metadata: &ServicesMetadata,
        typesense_available: bool,
        garage_available: bool,
    ) -> Self {
        Self {
            valkey: highest_served_major(metadata, ServiceType::Valkey).is_some(),
            typesense: typesense_available,
            garage: garage_available,
        }
    }
}

/// Which shared services a read of the native builds asks the network
/// about. An unasked service is reported as served: nothing was asked, and
/// an open question is not a warning.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SharedUse {
    pub typesense: bool,
    pub garage: bool,
}

impl SharedUse {
    pub fn any(self) -> bool {
        self.typesense || self.garage
    }
}

/// Why a project cannot come back native on this machine at all. Unlike a
/// warning, it refuses the switch whatever the developer validated, before
/// anything moves: the project stays in its pod (ADR 0025).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum NativePlanBlock {
    /// The project's PHP version has no native build installed, and this
    /// platform's metadata does not list it: no PHP-FPM could serve it until
    /// a build is published.
    PhpUnavailable { version: String },
    /// The project's PHP version has no native build installed, and this
    /// platform's metadata lists it past its end of life: no build will be
    /// installed, the project has to move to a supported version.
    PhpEndOfLife { version: String },
}

/// What the plan asks for before a project comes back native.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct NativeSwitchPlan {
    /// The project's PHP version, when no native build of it is installed
    /// and this platform serves one: installed first, before the services.
    pub php_install: Option<String>,
    pub installs: Vec<NativeInstall>,
    pub env_writes: Vec<EnvWrite>,
    pub warnings: Vec<NativePlanWarning>,
    pub blocked: Option<NativePlanBlock>,
}

impl NativeSwitchPlan {
    /// Whether the plan asks for nothing at all: the switch then goes
    /// straight through, with nothing to show.
    pub fn is_empty(&self) -> bool {
        self.php_install.is_none()
            && self.installs.is_empty()
            && self.env_writes.is_empty()
            && self.warnings.is_empty()
            && self.blocked.is_none()
    }

    /// Refuses the switch while the developer has not validated a plan that
    /// has something to say: nothing installs and nothing is written to the
    /// `.env` without that validation, warnings included, they are what
    /// the developer decides with (ADR 0025). A blocked plan refuses it
    /// whatever was validated.
    pub fn require_consent(&self, accepted: bool) -> Result<()> {
        match &self.blocked {
            Some(NativePlanBlock::PhpUnavailable { version }) => {
                return Err(ServiceError::PhpUnavailableNatively {
                    version: version.clone(),
                });
            }
            Some(NativePlanBlock::PhpEndOfLife { version }) => {
                return Err(ServiceError::PhpEndOfLifeNatively {
                    version: version.clone(),
                });
            }
            None => {}
        }
        if accepted || self.is_empty() {
            return Ok(());
        }
        Err(ServiceError::NativePlanNotAccepted)
    }
}

/// The highest major the current platform's metadata serves for a service,
/// `None` when it serves none at all.
fn highest_served_major(metadata: &ServicesMetadata, service_type: ServiceType) -> Option<String> {
    metadata
        .get(service_type.as_str())?
        .keys()
        .max_by_key(|major| major.parse::<u32>().unwrap_or(0))
        .cloned()
}

/// The major a member actually comes back on, once the platform's metadata
/// has had its say: the one it runs when that is served, the highest one
/// served otherwise, `None` when this platform serves that engine nothing.
/// Anything but the member's own major warns: the rule of same version no
/// longer holds, so its data stays in the pod (ADR 0025).
fn served_major(
    metadata: &ServicesMetadata,
    service_type: ServiceType,
    major: String,
    warnings: &mut Vec<NativePlanWarning>,
) -> Option<String> {
    if metadata
        .get(service_type.as_str())
        .is_some_and(|majors| majors.contains_key(&major))
    {
        return Some(major);
    }
    let fallback = highest_served_major(metadata, service_type);
    warnings.push(NativePlanWarning::MemberMajorUnavailable {
        service: service_type,
        major,
        fallback: fallback.clone(),
    });
    fallback
}

/// How a member comes back native: the instance it joins, and the port it
/// joins it on.
struct MemberPlan {
    install: Option<NativeInstall>,
    port: u16,
}

/// Where a member of `service_type` at `major` comes back, among the
/// installed services, following the three cases of ADR 0025: an instance
/// of that major on `env_port` asks for nothing, one listening elsewhere
/// moves the project's address, and none at all installs, on `env_port`
/// when it is free, on the next free port otherwise.
fn plan_member(
    installed: &[ServiceVersion],
    service_type: ServiceType,
    major: &str,
    env_port: u16,
) -> MemberPlan {
    let of_major =
        |service: &&ServiceVersion| service.service_type == service_type && service.major == major;
    if let Some(instance) = installed
        .iter()
        .find(|service| of_major(service) && service.port == env_port)
    {
        return MemberPlan {
            install: None,
            port: instance.port,
        };
    }
    if let Some(instance) = installed.iter().find(of_major) {
        return MemberPlan {
            install: None,
            port: instance.port,
        };
    }
    let used: Vec<u16> = installed.iter().map(|service| service.port).collect();
    let port = if used.contains(&env_port) {
        next_free_port(service_type.default_port(), &used)
    } else {
        env_port
    };
    MemberPlan {
        install: Some(NativeInstall {
            service_type,
            major: major.to_string(),
            port,
        }),
        port,
    }
}

/// One stateful member as the plan takes it in hand: what it runs, where
/// its `.env` addresses it, and how that address is spelled.
struct MemberRequest<'a> {
    service_type: ServiceType,
    major: String,
    /// The port the project's `.env` currently names.
    env_port: u16,
    port_key: PortKey,
    /// This member's connection spelled as a URL on a given port, for the
    /// keys that carry one.
    url: &'a dyn Fn(u16) -> String,
}

/// The `.env` write that moves a member to `port`, in the shape the key
/// carrying that port takes: the split key on its own, or the whole URL
/// rebuilt around the new port, which is what the creation writes and what
/// the PHP member is pinned to, both on 127.0.0.1.
///
/// `None` when the key cannot be rewritten without dropping what the
/// derivation does not read; the caller warns instead.
fn env_write(member: &MemberRequest<'_>, port: u16) -> Option<EnvWrite> {
    match member.port_key {
        PortKey::Split(key) => Some(EnvWrite {
            key: key.to_string(),
            value: port.to_string(),
            port,
        }),
        PortKey::Url(key) => Some(EnvWrite {
            key: key.to_string(),
            value: (member.url)(port),
            port,
        }),
        PortKey::MessengerDsn => None,
    }
}

/// One member's half of the plan: the major this platform actually serves,
/// where that member comes back, and the `.env` write that follows it.
fn plan_stateful_member(
    installed: &[ServiceVersion],
    metadata: &ServicesMetadata,
    member: MemberRequest<'_>,
    plan: &mut NativeSwitchPlan,
) {
    let Some(major) = served_major(
        metadata,
        member.service_type,
        member.major.clone(),
        &mut plan.warnings,
    ) else {
        return;
    };
    let resolved = plan_member(installed, member.service_type, &major, member.env_port);
    plan.installs.extend(resolved.install);
    if resolved.port == member.env_port {
        return;
    }
    match env_write(&member, resolved.port) {
        Some(write) => plan.env_writes.push(write),
        None => plan.warnings.push(NativePlanWarning::PortNotWritable {
            service: member.service_type,
            port: resolved.port,
        }),
    }
}

/// Writes the plan's moves into the project's `.env`, the file the
/// creation writes and the derivation reads. Only keys the project already
/// spells out move, each keeping its own quoting: adding one would make the
/// app read a value it never asked for.
pub async fn apply_env_writes(project_path: &Path, writes: &[EnvWrite]) -> Result<()> {
    if writes.is_empty() {
        return Ok(());
    }
    let values: Vec<(&str, &str)> = writes
        .iter()
        .map(|write| (write.key.as_str(), write.value.as_str()))
        .collect();
    let path = project_path.join(".env");
    update_existing_env_values(&path, &values)
        .await
        .map_err(|e| {
            ServiceError::InitFailed(format!(
                "the .env at {} is not writable: {e}",
                path.display()
            ))
        })
}

/// Computes what a project needs before it comes back to the Native mode.
pub fn build_plan(inputs: &NativePlanInputs<'_>) -> NativeSwitchPlan {
    let mut plan = NativeSwitchPlan::default();
    match inputs.php {
        PhpLine::Installed => {}
        PhpLine::Served(version) => plan.php_install = Some(version.to_string()),
        PhpLine::Unserved(version) => {
            plan.blocked = Some(NativePlanBlock::PhpUnavailable {
                version: version.to_string(),
            });
        }
        PhpLine::EndOfLife(version) => {
            plan.blocked = Some(NativePlanBlock::PhpEndOfLife {
                version: version.to_string(),
            });
        }
    }
    if let Some(database) = &inputs.derived.database {
        let service_type = native_link::database_service_type(database.engine);
        if inputs.copy_due.database {
            plan.warnings.push(NativePlanWarning::MemberNeverFilled {
                service: service_type,
            });
        }
        plan_stateful_member(
            inputs.installed,
            inputs.metadata,
            MemberRequest {
                service_type,
                // The deposited member is the data: its own major is what
                // the project must come back on, and only a project with
                // no member yet falls back to its native instance, the
                // same answer the pod resolution reads (ADR 0025).
                major: native_link::database_major(
                    inputs.installed,
                    database.engine,
                    database.port,
                    inputs.deposited_database.as_ref(),
                ),
                env_port: database.port,
                port_key: database.port_key,
                url: &|port| database.connection_url(port),
            },
            &mut plan,
        );
    }
    if let Some(cache) = &inputs.derived.cache {
        // No birth choice here: a project coming back native was born long
        // ago, and its engine is settled by its deposit, by its native
        // instance only when it has none.
        let (engine, major) = native_link::resolve_cache(
            inputs.installed,
            cache.port,
            inputs.deposited_cache.as_ref(),
            None,
        );
        // The keys of a Redis or Valkey instance carry no project of
        // their own: their prefix is the only thing that does, and a
        // project whose configuration gives them none crosses with none of
        // them, in either direction.
        if cache.prefixes == CachePrefixes::Unknown {
            plan.warnings.push(NativePlanWarning::CachePrefixesUnknown);
        }
        let mut service_type = native_link::cache_service_type(engine);
        let mut major = major;
        // Valkey has no binary on every platform the metadata serves. The
        // `.env` says `redis` either way, so only the port can move: the
        // project comes back on a native Redis instead.
        if highest_served_major(inputs.metadata, service_type).is_none()
            && let Some(fallback_major) = highest_served_major(inputs.metadata, ServiceType::Redis)
        {
            service_type = ServiceType::Redis;
            major = fallback_major;
        }
        // Whatever led here, a member the pod does not run is a member its
        // keys cannot be copied into: the deposit is what the pod runs, and
        // the copy only crosses between the same version (ADR 0025).
        if let Some((pod_engine, pod_major)) = &inputs.deposited_cache {
            let pod_service = native_link::cache_service_type(*pod_engine);
            if pod_service != service_type || *pod_major != major {
                plan.warnings.push(NativePlanWarning::CacheNotCopied {
                    pod_service,
                    pod_major: pod_major.clone(),
                    native_service: service_type,
                    native_major: major.clone(),
                });
            }
        }
        if inputs.copy_due.cache {
            plan.warnings.push(NativePlanWarning::MemberNeverFilled {
                service: service_type,
            });
        }
        plan_stateful_member(
            inputs.installed,
            inputs.metadata,
            MemberRequest {
                service_type,
                major,
                env_port: cache.port,
                port_key: cache.port_key,
                url: &|port| cache.connection_url(port),
            },
            &mut plan,
        );
    }
    // The shared services never become plan actions: they stay native in
    // both modes where a binary exists, and where none does the project
    // simply loses them on its way back.
    if inputs.derived.shared.typesense && !inputs.typesense_available {
        plan.warnings
            .push(NativePlanWarning::SharedServiceUnavailable {
                service: SharedService::Typesense,
            });
    }
    if inputs.derived.shared.s3_endpoint.is_some() && !inputs.garage_available {
        plan.warnings
            .push(NativePlanWarning::SharedServiceUnavailable {
                service: SharedService::Garage,
            });
    }
    plan
}

#[cfg(test)]
mod tests {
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

    #[test]
    fn a_member_major_no_instance_runs_is_installed_on_the_env_port() {
        // The native side is never assumed installed (ADR 0025): a project
        // that only ever ran in its pod comes back to an engine that has to
        // be downloaded first, and the `.env` port is free, so it stays.
        let derived = laravel("DB_CONNECTION=mariadb\nDB_PORT=3306\n");
        let plan = build_plan(&NativePlanInputs {
            derived: &derived,
            installed: &[],
            deposited_database: None,
            deposited_cache: None,
            copy_due: CopyDue::default(),
            metadata: &macos_metadata(),
            typesense_available: true,
            garage_available: true,
            php: PhpLine::Installed,
        });
        assert_eq!(
            plan.installs,
            vec![NativeInstall {
                service_type: ServiceType::MariaDB,
                major: "12".to_string(),
                port: 3306,
            }]
        );
    }

    #[test]
    fn an_instance_of_the_member_major_on_the_env_port_asks_for_nothing() {
        // The project's native instance IS the installed service of its
        // engine listening on its `.env` port: the member carries that
        // major, so coming back needs nothing.
        let derived = laravel("DB_CONNECTION=mariadb\nDB_PORT=3306\n");
        let installed = [service(ServiceType::MariaDB, "11", 3306)];
        let plan = build_plan(&NativePlanInputs {
            derived: &derived,
            installed: &installed,
            deposited_database: None,
            deposited_cache: None,
            copy_due: CopyDue::default(),
            metadata: &macos_metadata(),
            typesense_available: true,
            garage_available: true,
            php: PhpLine::Installed,
        });
        assert_eq!(plan.installs, vec![]);
    }

    #[test]
    fn an_instance_of_the_member_major_listening_elsewhere_moves_the_env() {
        // MariaDB 12 runs, but on the port another engine already took:
        // the project comes back to that instance, and its `.env` follows.
        let derived = laravel("DB_CONNECTION=mariadb\nDB_PORT=3306\n");
        let installed = [service(ServiceType::MariaDB, "12", 3307)];
        let plan = build_plan(&NativePlanInputs {
            derived: &derived,
            installed: &installed,
            deposited_database: None,
            deposited_cache: None,
            copy_due: CopyDue::default(),
            metadata: &macos_metadata(),
            typesense_available: true,
            garage_available: true,
            php: PhpLine::Installed,
        });
        assert_eq!(plan.installs, vec![]);
        assert_eq!(
            plan.env_writes,
            vec![EnvWrite {
                key: "DB_PORT".to_string(),
                value: "3307".to_string(),
                port: 3307,
            }]
        );
    }

    #[test]
    fn an_env_port_another_engine_holds_installs_beside_it_and_moves_the_env() {
        // MySQL and MariaDB both default to 3306: the project comes back to
        // a MariaDB installed on the next free port, and its `.env` follows.
        let derived = laravel("DB_CONNECTION=mariadb\nDB_PORT=3306\n");
        let installed = [service(ServiceType::MySQL, "9", 3306)];
        let plan = build_plan(&NativePlanInputs {
            derived: &derived,
            installed: &installed,
            deposited_database: None,
            deposited_cache: None,
            copy_due: CopyDue::default(),
            metadata: &macos_metadata(),
            typesense_available: true,
            garage_available: true,
            php: PhpLine::Installed,
        });
        assert_eq!(
            plan.installs,
            vec![NativeInstall {
                service_type: ServiceType::MariaDB,
                major: "12".to_string(),
                port: 3307,
            }]
        );
        assert_eq!(
            plan.env_writes,
            vec![EnvWrite {
                key: "DB_PORT".to_string(),
                value: "3307".to_string(),
                port: 3307,
            }]
        );
    }

    #[test]
    fn the_database_member_comes_back_on_the_major_its_deposit_records() {
        // The deposited member is what actually holds the data, and the
        // copy only crosses between the same version (ADR 0025): a project
        // whose member runs MariaDB 10 comes back on MariaDB 10, even where
        // a MariaDB 12 already listens on its `.env` port.
        let derived = laravel("DB_CONNECTION=mariadb\nDB_PORT=3306\n");
        let installed = [service(ServiceType::MariaDB, "12", 3306)];
        let plan = build_plan(&NativePlanInputs {
            derived: &derived,
            installed: &installed,
            deposited_database: Some((DatabaseEngine::MariaDb, "10".to_string())),
            deposited_cache: None,
            copy_due: CopyDue::default(),
            metadata: &macos_metadata(),
            typesense_available: true,
            garage_available: true,
            php: PhpLine::Installed,
        });
        assert_eq!(
            plan.installs,
            vec![NativeInstall {
                service_type: ServiceType::MariaDB,
                major: "10".to_string(),
                port: 3307,
            }]
        );
        assert_eq!(
            plan.env_writes,
            vec![EnvWrite {
                key: "DB_PORT".to_string(),
                value: "3307".to_string(),
                port: 3307,
            }]
        );
        assert_eq!(plan.warnings, vec![]);
    }

    #[test]
    fn a_database_member_on_a_major_the_platform_dropped_leaves_its_data_behind() {
        // The platform serves no binary for the major the member runs: the
        // project comes back on the highest one served, the rule of same
        // version no longer holds, and the plan says the data stays in the
        // pod, the same sentence a cache gets.
        let derived = laravel("DB_CONNECTION=mariadb\nDB_PORT=3306\n");
        let plan = build_plan(&NativePlanInputs {
            derived: &derived,
            installed: &[],
            deposited_database: Some((DatabaseEngine::MariaDb, "9".to_string())),
            deposited_cache: None,
            copy_due: CopyDue::default(),
            metadata: &macos_metadata(),
            typesense_available: true,
            garage_available: true,
            php: PhpLine::Installed,
        });
        assert_eq!(
            plan.warnings,
            vec![NativePlanWarning::MemberMajorUnavailable {
                service: ServiceType::MariaDB,
                major: "9".to_string(),
                fallback: Some("12".to_string()),
            }]
        );
        assert_eq!(
            plan.installs,
            vec![NativeInstall {
                service_type: ServiceType::MariaDB,
                major: "12".to_string(),
                port: 3306,
            }]
        );
    }

    #[test]
    fn the_cache_member_comes_back_on_the_engine_and_major_its_deposit_records() {
        // The `.env` only ever says `redis`: the deposited member is what
        // names Valkey, and the major it carries is the one to install.
        let derived = laravel("CACHE_STORE=redis\nREDIS_HOST=127.0.0.1\nREDIS_PORT=6379\n");
        let plan = build_plan(&NativePlanInputs {
            derived: &derived,
            installed: &[],
            deposited_database: None,
            deposited_cache: Some((CacheEngine::Valkey, "9".to_string())),
            copy_due: CopyDue::default(),
            metadata: &macos_metadata(),
            typesense_available: true,
            garage_available: true,
            php: PhpLine::Installed,
        });
        assert_eq!(
            plan.installs,
            vec![NativeInstall {
                service_type: ServiceType::Valkey,
                major: "9".to_string(),
                port: 6379,
            }]
        );
        assert_eq!(plan.env_writes, vec![]);
    }

    #[test]
    fn a_cache_instance_listening_elsewhere_moves_the_env() {
        let derived = laravel("CACHE_STORE=redis\nREDIS_HOST=127.0.0.1\nREDIS_PORT=6379\n");
        let installed = [service(ServiceType::Redis, "8", 6380)];
        let plan = build_plan(&NativePlanInputs {
            derived: &derived,
            installed: &installed,
            deposited_database: None,
            deposited_cache: None,
            copy_due: CopyDue::default(),
            metadata: &macos_metadata(),
            typesense_available: true,
            garage_available: true,
            php: PhpLine::Installed,
        });
        assert_eq!(plan.installs, vec![]);
        assert_eq!(
            plan.env_writes,
            vec![EnvWrite {
                key: "REDIS_PORT".to_string(),
                value: "6380".to_string(),
                port: 6380,
            }]
        );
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

    #[test]
    fn a_cache_engine_the_platform_has_no_binary_for_comes_back_as_redis() {
        // The metadata decides, never the platform's name: a project whose
        // pod runs Valkey comes back to a Redis on its `.env` port, and its
        // keys stay in the pod's volume.
        let derived = laravel("CACHE_STORE=redis\nREDIS_HOST=127.0.0.1\nREDIS_PORT=6379\n");
        let plan = build_plan(&NativePlanInputs {
            derived: &derived,
            installed: &[],
            deposited_database: None,
            deposited_cache: Some((CacheEngine::Valkey, "9".to_string())),
            copy_due: CopyDue::default(),
            metadata: &windows_metadata(),
            typesense_available: false,
            garage_available: false,
            php: PhpLine::Installed,
        });
        assert_eq!(
            plan.installs,
            vec![NativeInstall {
                service_type: ServiceType::Redis,
                major: "8".to_string(),
                port: 6379,
            }]
        );
        assert_eq!(plan.env_writes, vec![]);
        assert_eq!(
            plan.warnings,
            vec![NativePlanWarning::CacheNotCopied {
                pod_service: ServiceType::Valkey,
                pod_major: "9".to_string(),
                native_service: ServiceType::Redis,
                native_major: "8".to_string(),
            }]
        );
    }

    #[test]
    fn a_member_major_the_platform_does_not_serve_falls_back_to_the_highest() {
        // The catalog pins an image for a major this platform has no binary
        // for: the project comes back on the highest one it does serve, and
        // the rule of same version no longer holds, so its data stays in
        // the pod.
        let derived = laravel("DB_CONNECTION=mariadb\nDB_PORT=3306\n");
        let plan = build_plan(&NativePlanInputs {
            derived: &derived,
            installed: &[],
            deposited_database: None,
            deposited_cache: None,
            copy_due: CopyDue::default(),
            metadata: &metadata(&[("mariadb", &["10", "11"])]),
            typesense_available: true,
            garage_available: true,
            php: PhpLine::Installed,
        });
        assert_eq!(
            plan.installs,
            vec![NativeInstall {
                service_type: ServiceType::MariaDB,
                major: "11".to_string(),
                port: 3306,
            }]
        );
        assert_eq!(
            plan.warnings,
            vec![NativePlanWarning::MemberMajorUnavailable {
                service: ServiceType::MariaDB,
                major: "12".to_string(),
                fallback: Some("11".to_string()),
            }]
        );
    }

    #[test]
    fn an_engine_the_platform_serves_nothing_for_installs_nothing() {
        // Nothing can be invented: the plan says so and installs nothing.
        let derived = laravel("DB_CONNECTION=pgsql\nDB_PORT=5432\n");
        let plan = build_plan(&NativePlanInputs {
            derived: &derived,
            installed: &[],
            deposited_database: None,
            deposited_cache: None,
            copy_due: CopyDue::default(),
            metadata: &metadata(&[("mariadb", &["12"])]),
            typesense_available: true,
            garage_available: true,
            php: PhpLine::Installed,
        });
        assert_eq!(plan.installs, vec![]);
        assert_eq!(
            plan.warnings,
            vec![NativePlanWarning::MemberMajorUnavailable {
                service: ServiceType::PostgreSQL,
                major: "19".to_string(),
                fallback: None,
            }]
        );
    }

    #[test]
    fn shared_services_the_platform_has_no_binary_for_warn_without_blocking() {
        // Typesense and Garage stay native in both modes where a binary
        // exists; where none does, they are pod members and do not come
        // back. The switch still goes through (ADR 0025).
        let derived = laravel(
            "SCOUT_DRIVER=typesense\nTYPESENSE_HOST=127.0.0.1\nTYPESENSE_PORT=8108\n\
             AWS_ENDPOINT=http://127.0.0.1:3900\n",
        );
        let plan = build_plan(&NativePlanInputs {
            derived: &derived,
            installed: &[],
            deposited_database: None,
            deposited_cache: None,
            copy_due: CopyDue::default(),
            metadata: &windows_metadata(),
            typesense_available: false,
            garage_available: false,
            php: PhpLine::Installed,
        });
        assert_eq!(plan.installs, vec![]);
        assert_eq!(
            plan.warnings,
            vec![
                NativePlanWarning::SharedServiceUnavailable {
                    service: SharedService::Typesense,
                },
                NativePlanWarning::SharedServiceUnavailable {
                    service: SharedService::Garage,
                },
            ]
        );
    }

    #[test]
    fn a_shared_service_with_a_binary_here_says_nothing() {
        let derived = laravel("SCOUT_DRIVER=typesense\nTYPESENSE_HOST=127.0.0.1\n");
        let plan = build_plan(&NativePlanInputs {
            derived: &derived,
            installed: &[],
            deposited_database: None,
            deposited_cache: None,
            copy_due: CopyDue::default(),
            metadata: &macos_metadata(),
            typesense_available: true,
            garage_available: true,
            php: PhpLine::Installed,
        });
        assert_eq!(plan.warnings, vec![]);
    }

    /// The project the platform cases are read on: a cache, Typesense and
    /// Garage.
    fn project_using_every_platform_service() -> DerivedServices {
        laravel(
            "CACHE_STORE=redis\nREDIS_HOST=127.0.0.1\nREDIS_PORT=6379\n\
             SCOUT_DRIVER=typesense\nTYPESENSE_HOST=127.0.0.1\nTYPESENSE_PORT=8108\n\
             AWS_ENDPOINT=http://127.0.0.1:3900\n",
        )
    }

    #[test]
    fn a_valkey_build_a_form_reads_as_missing_is_a_cache_the_plan_leaves_behind() {
        // The shared services travel as the command layer's own probes, the
        // same booleans on both sides. Valkey is the one fact read twice,
        // by the form and by the plan, so it is the one held here: on every
        // bench, a build the form says is missing is a Valkey member whose
        // keys the plan leaves in the pod, whatever it lands on.
        let derived = project_using_every_platform_service();
        let neither_engine = metadata(&[("mariadb", &["12"])]);
        for metadata in [windows_metadata(), macos_metadata(), neither_engine] {
            let builds = NativeBuilds::read(&metadata, true, true);
            let plan = build_plan(&NativePlanInputs {
                derived: &derived,
                installed: &[],
                deposited_database: None,
                deposited_cache: Some((CacheEngine::Valkey, "9".to_string())),
                copy_due: CopyDue::default(),
                metadata: &metadata,
                typesense_available: builds.typesense,
                garage_available: builds.garage,
                php: PhpLine::Installed,
            });
            let leaves_the_cache_behind = plan.warnings.iter().any(|warning| {
                matches!(
                    warning,
                    NativePlanWarning::CacheNotCopied { .. }
                        | NativePlanWarning::MemberMajorUnavailable {
                            service: ServiceType::Valkey,
                            ..
                        }
                )
            });
            assert_eq!(!builds.valkey, leaves_the_cache_behind);
        }
        assert!(!NativeBuilds::read(&windows_metadata(), true, true).valkey);
        assert!(NativeBuilds::read(&macos_metadata(), true, true).valkey);
    }

    #[test]
    fn the_project_that_warns_three_times_on_windows_says_nothing_on_macos() {
        // The same project on both benches, a Valkey member, Typesense and
        // Garage: only the metadata differs, and the platform that serves
        // every binary installs the member's own engine and warns of
        // nothing.
        let derived = project_using_every_platform_service();
        let plan_on = |metadata: &ServicesMetadata, shared_available: bool| {
            build_plan(&NativePlanInputs {
                derived: &derived,
                installed: &[],
                deposited_database: None,
                deposited_cache: Some((CacheEngine::Valkey, "9".to_string())),
                copy_due: CopyDue::default(),
                metadata,
                typesense_available: shared_available,
                garage_available: shared_available,
                php: PhpLine::Installed,
            })
        };

        let windows = plan_on(&windows_metadata(), false);
        assert_eq!(
            windows.warnings,
            vec![
                NativePlanWarning::CacheNotCopied {
                    pod_service: ServiceType::Valkey,
                    pod_major: "9".to_string(),
                    native_service: ServiceType::Redis,
                    native_major: "8".to_string(),
                },
                NativePlanWarning::SharedServiceUnavailable {
                    service: SharedService::Typesense,
                },
                NativePlanWarning::SharedServiceUnavailable {
                    service: SharedService::Garage,
                },
            ]
        );
        // None of them blocks: the developer's validation lets it through.
        assert!(windows.require_consent(true).is_ok());

        let macos = plan_on(&macos_metadata(), true);
        assert_eq!(
            macos.installs,
            vec![NativeInstall {
                service_type: ServiceType::Valkey,
                major: "9".to_string(),
                port: 6379,
            }]
        );
        assert_eq!(macos.warnings, vec![]);
    }

    #[test]
    fn a_port_a_connection_url_carries_is_written_back_into_that_url() {
        // A Symfony project has no split keys: Doctrine reads DATABASE_URL
        // alone, so the port moves inside it and every other component the
        // recipe wrote stands.
        let derived = env_services::derive_services(
            "DATABASE_URL=\"mysql://root@127.0.0.1:3306/app?serverVersion=12.3.3-MariaDB&charset=utf8mb4\"\n",
            Dialect::Symfony,
        );
        let installed = [service(ServiceType::MySQL, "9", 3306)];
        let plan = build_plan(&NativePlanInputs {
            derived: &derived,
            installed: &installed,
            deposited_database: None,
            deposited_cache: None,
            copy_due: CopyDue::default(),
            metadata: &macos_metadata(),
            typesense_available: true,
            garage_available: true,
            php: PhpLine::Installed,
        });
        assert_eq!(
            plan.installs,
            vec![NativeInstall {
                service_type: ServiceType::MariaDB,
                major: "12".to_string(),
                port: 3307,
            }]
        );
        assert_eq!(
            plan.env_writes,
            vec![EnvWrite {
                key: "DATABASE_URL".to_string(),
                value:
                    "mysql://root@127.0.0.1:3307/app?serverVersion=12.3.3-MariaDB&charset=utf8mb4"
                        .to_string(),
                port: 3307,
            }]
        );
    }

    #[test]
    fn a_plan_that_asks_for_nothing_lets_the_switch_through() {
        let derived = laravel("DB_CONNECTION=mariadb\nDB_PORT=3306\n");
        let installed = [service(ServiceType::MariaDB, "11", 3306)];
        let plan = build_plan(&NativePlanInputs {
            derived: &derived,
            installed: &installed,
            deposited_database: None,
            deposited_cache: None,
            copy_due: CopyDue::default(),
            metadata: &macos_metadata(),
            typesense_available: true,
            garage_available: true,
            php: PhpLine::Installed,
        });
        assert!(plan.is_empty());
        assert!(plan.require_consent(false).is_ok());
    }

    #[test]
    fn nothing_is_installed_or_written_without_the_developer_validating_it() {
        // The plan precedes every install and every write (ADR 0025): an
        // unvalidated one refuses the gesture before anything moves.
        let derived = laravel("DB_CONNECTION=mariadb\nDB_PORT=3306\n");
        let plan = build_plan(&NativePlanInputs {
            derived: &derived,
            installed: &[],
            deposited_database: None,
            deposited_cache: None,
            copy_due: CopyDue::default(),
            metadata: &macos_metadata(),
            typesense_available: true,
            garage_available: true,
            php: PhpLine::Installed,
        });
        assert!(!plan.is_empty());
        assert!(matches!(
            plan.require_consent(false),
            Err(ServiceError::NativePlanNotAccepted)
        ));
        assert!(plan.require_consent(true).is_ok());
    }

    #[test]
    fn a_plan_that_only_warns_still_has_to_be_seen() {
        // Typesense has no binary here: nothing installs, nothing is
        // written, and the developer still decides with that in hand.
        let derived = laravel("SCOUT_DRIVER=typesense\nTYPESENSE_HOST=127.0.0.1\n");
        let plan = build_plan(&NativePlanInputs {
            derived: &derived,
            installed: &[],
            deposited_database: None,
            deposited_cache: None,
            copy_due: CopyDue::default(),
            metadata: &windows_metadata(),
            typesense_available: false,
            garage_available: false,
            php: PhpLine::Installed,
        });
        assert_eq!(plan.installs, vec![]);
        assert_eq!(plan.env_writes, vec![]);
        assert!(!plan.is_empty());
        assert!(matches!(
            plan.require_consent(false),
            Err(ServiceError::NativePlanNotAccepted)
        ));
    }

    #[tokio::test]
    async fn applying_the_writes_moves_the_keys_the_env_already_has() {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::write(
            dir.path().join(".env"),
            "APP_NAME=Laravel\nDB_CONNECTION=mariadb\nDB_PORT=3306\n# DB_SOCKET=\n",
        )
        .expect("write .env");
        apply_env_writes(
            dir.path(),
            &[EnvWrite {
                key: "DB_PORT".to_string(),
                value: "3307".to_string(),
                port: 3307,
            }],
        )
        .await
        .expect("apply");
        assert_eq!(
            std::fs::read_to_string(dir.path().join(".env")).expect("read"),
            "APP_NAME=Laravel\nDB_CONNECTION=mariadb\nDB_PORT=3307\n# DB_SOCKET=\n"
        );
    }

    #[tokio::test]
    async fn applying_the_writes_keeps_the_quoting_and_creates_no_key() {
        // The doctrine-bundle recipe quotes DATABASE_URL: a plan that moves
        // its port writes it back the way the project spells it, and never
        // adds a key the project does not have.
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::write(
            dir.path().join(".env"),
            "APP_ENV=dev\nDATABASE_URL=\"mysql://root@127.0.0.1:3306/app?charset=utf8mb4\"\n",
        )
        .expect("write .env");
        apply_env_writes(
            dir.path(),
            &[
                EnvWrite {
                    key: "DATABASE_URL".to_string(),
                    value: "mysql://root@127.0.0.1:3307/app?charset=utf8mb4".to_string(),
                    port: 3307,
                },
                EnvWrite {
                    key: "REDIS_PORT".to_string(),
                    value: "6380".to_string(),
                    port: 6380,
                },
            ],
        )
        .await
        .expect("apply");
        assert_eq!(
            std::fs::read_to_string(dir.path().join(".env")).expect("read"),
            "APP_ENV=dev\nDATABASE_URL=\"mysql://root@127.0.0.1:3307/app?charset=utf8mb4\"\n"
        );
    }

    #[test]
    fn a_cache_member_comes_back_beside_the_native_instance_of_the_other_engine() {
        // The pod runs Valkey and a native Redis holds the `.env` port: the
        // member carries the keys, so it decides, and the plan installs its
        // engine on a free port beside that Redis, writing the move to the
        // `.env` (ADR 0025). Nothing stays behind, so nothing is warned.
        let derived = laravel("CACHE_STORE=redis\nREDIS_HOST=127.0.0.1\nREDIS_PORT=6379\n");
        let installed = [service(ServiceType::Redis, "8", 6379)];
        let plan = build_plan(&NativePlanInputs {
            derived: &derived,
            installed: &installed,
            deposited_database: None,
            deposited_cache: Some((CacheEngine::Valkey, "9".to_string())),
            copy_due: CopyDue::default(),
            metadata: &macos_metadata(),
            typesense_available: true,
            garage_available: true,
            php: PhpLine::Installed,
        });
        assert_eq!(
            plan.installs,
            vec![NativeInstall {
                service_type: ServiceType::Valkey,
                major: "9".to_string(),
                port: 6380,
            }]
        );
        assert_eq!(
            plan.env_writes,
            vec![EnvWrite {
                key: "REDIS_PORT".to_string(),
                value: "6380".to_string(),
                port: 6380,
            }]
        );
        assert_eq!(plan.warnings, vec![]);
    }

    #[test]
    fn a_cache_coming_back_on_its_own_engine_and_major_says_nothing() {
        let derived = laravel("CACHE_STORE=redis\nREDIS_HOST=127.0.0.1\nREDIS_PORT=6379\n");
        let installed = [service(ServiceType::Valkey, "9", 6379)];
        let plan = build_plan(&NativePlanInputs {
            derived: &derived,
            installed: &installed,
            deposited_database: None,
            deposited_cache: Some((CacheEngine::Valkey, "9".to_string())),
            copy_due: CopyDue::default(),
            metadata: &macos_metadata(),
            typesense_available: true,
            garage_available: true,
            php: PhpLine::Installed,
        });
        assert!(plan.is_empty());
    }

    #[test]
    fn an_env_port_another_major_holds_installs_beside_it_and_moves_the_env() {
        // MariaDB 10 is the project's native instance, so its member runs
        // 10, but this platform stopped serving 10, so the project comes
        // back on 11, which cannot take the port 10 already holds.
        let derived = laravel("DB_CONNECTION=mariadb\nDB_PORT=3306\n");
        let installed = [service(ServiceType::MariaDB, "10", 3306)];
        let plan = build_plan(&NativePlanInputs {
            derived: &derived,
            installed: &installed,
            deposited_database: None,
            deposited_cache: None,
            copy_due: CopyDue::default(),
            metadata: &metadata(&[("mariadb", &["11"])]),
            typesense_available: true,
            garage_available: true,
            php: PhpLine::Installed,
        });
        assert_eq!(
            plan.installs,
            vec![NativeInstall {
                service_type: ServiceType::MariaDB,
                major: "11".to_string(),
                port: 3307,
            }]
        );
        assert_eq!(
            plan.env_writes,
            vec![EnvWrite {
                key: "DB_PORT".to_string(),
                value: "3307".to_string(),
                port: 3307,
            }]
        );
    }

    #[test]
    fn a_port_only_a_messenger_dsn_names_is_moved_by_hand() {
        // Rebuilding that DSN would drop the stream name and the transport
        // options the derivation never reads, so the plan says so instead
        // of writing a value it cannot spell.
        let derived = env_services::derive_services(
            "MESSENGER_TRANSPORT_DSN=redis://127.0.0.1:6379/messages\n",
            Dialect::Symfony,
        );
        let installed = [service(ServiceType::Redis, "8", 6380)];
        let plan = build_plan(&NativePlanInputs {
            derived: &derived,
            installed: &installed,
            deposited_database: None,
            deposited_cache: None,
            copy_due: CopyDue::default(),
            metadata: &macos_metadata(),
            typesense_available: true,
            garage_available: true,
            php: PhpLine::Installed,
        });
        assert_eq!(plan.installs, vec![]);
        assert_eq!(plan.env_writes, vec![]);
        assert_eq!(
            plan.warnings,
            vec![
                // A Symfony project names its own cache keys, so none of
                // them crosses either way.
                NativePlanWarning::CachePrefixesUnknown,
                NativePlanWarning::PortNotWritable {
                    service: ServiceType::Redis,
                    port: 6380,
                },
            ]
        );
    }

    #[test]
    fn keys_nothing_tells_apart_stay_where_they_are_in_either_direction() {
        // The prefix of a project's keys is the only thing that tells them
        // from another project's inside an instance both modes share: a
        // configuration giving them none carries none of them, and the
        // plan says so at every passage, it is shown going out as much as
        // coming back (ADR 0025).
        let installed = [service(ServiceType::Redis, "8", 6379)];
        let metadata = macos_metadata();
        let plan = |derived: &DerivedServices| {
            build_plan(&NativePlanInputs {
                derived,
                installed: &installed,
                deposited_database: None,
                deposited_cache: Some((CacheEngine::Redis, "8".to_string())),
                copy_due: CopyDue::default(),
                metadata: &metadata,
                typesense_available: true,
                garage_available: true,
                php: PhpLine::Installed,
            })
        };
        let unknown =
            env_services::derive_services("REDIS_URL=redis://127.0.0.1:6379\n", Dialect::Symfony);
        assert_eq!(
            plan(&unknown).warnings,
            vec![NativePlanWarning::CachePrefixesUnknown]
        );
        // A Laravel project's own prefixes say it all, and the plan has
        // nothing to warn about.
        let known = env_services::derive_services(
            "APP_NAME=Laravel\nCACHE_STORE=redis\nREDIS_PORT=6379\n",
            Dialect::Laravel,
        );
        assert_eq!(plan(&known).warnings, vec![]);
    }

    #[test]
    fn a_member_never_filled_is_announced_as_coming_back_without_a_copy() {
        // The entry failed before the member received anything, so the
        // native instance is still the only truth: nothing comes back from
        // that member, and the developer validates it (issue #205).
        let derived =
            laravel("DB_CONNECTION=mariadb\nDB_PORT=3306\nCACHE_STORE=redis\nREDIS_PORT=6379\n");
        let installed = [
            service(ServiceType::MariaDB, "12", 3306),
            service(ServiceType::Redis, "8", 6379),
        ];
        let plan = build_plan(&NativePlanInputs {
            derived: &derived,
            installed: &installed,
            deposited_database: Some((DatabaseEngine::MariaDb, "12".into())),
            deposited_cache: Some((CacheEngine::Redis, "8".into())),
            copy_due: CopyDue {
                database: true,
                cache: false,
            },
            metadata: &macos_metadata(),
            typesense_available: true,
            garage_available: true,
            php: PhpLine::Installed,
        });
        assert_eq!(
            plan.warnings,
            vec![NativePlanWarning::MemberNeverFilled {
                service: ServiceType::MariaDB
            }]
        );
        assert!(plan.require_consent(false).is_err());
    }

    /// PHP lines as binaries.fadogen.app lists them: 8.1 still listed past
    /// its end of life, and no 9.0, a line the images could serve before
    /// any native build of it is published.
    fn php_metadata() -> HashMap<String, PhpVersionMeta> {
        [
            ("8.1", true),
            ("8.3", false),
            ("8.4", false),
            ("8.5", false),
        ]
        .into_iter()
        .map(|(version, is_eol)| {
            (
                version.to_string(),
                PhpVersionMeta {
                    latest: format!("{version}.0"),
                    filename: format!("php-{version}.tar.gz"),
                    sha256: "sha".to_string(),
                    is_eol,
                },
            )
        })
        .collect()
    }

    fn plan_with_php(php: PhpLine<'_>) -> NativeSwitchPlan {
        let derived = laravel("DB_CONNECTION=mariadb\nDB_PORT=3306\n");
        let installed = [service(ServiceType::MariaDB, "12", 3306)];
        build_plan(&NativePlanInputs {
            derived: &derived,
            installed: &installed,
            deposited_database: Some((DatabaseEngine::MariaDb, "12".to_string())),
            deposited_cache: None,
            copy_due: CopyDue::default(),
            metadata: &macos_metadata(),
            typesense_available: true,
            garage_available: true,
            php,
        })
    }

    #[test]
    fn the_default_php_version_or_an_installed_one_needs_nothing() {
        // The default marker follows the default native version, which is
        // installed by definition: nothing is asked of the installed list.
        assert!(PhpLine::is_installed(VERSION_DEFAULT, |_| unreachable!()));
        assert!(PhpLine::is_installed("8.4", |version| version == "8.4"));
        assert!(!PhpLine::is_installed("8.6", |version| version == "8.4"));

        let plan = plan_with_php(PhpLine::Installed);
        assert!(plan.is_empty());
        assert!(plan.require_consent(false).is_ok());
    }

    #[test]
    fn a_php_version_the_platform_serves_is_installed_with_the_plan() {
        // A project born in its pod on a version never installed natively:
        // its PHP-FPM is what it renders to once back, so the plan installs
        // it, under the same validation as the services.
        let metadata = php_metadata();
        let php = PhpLine::missing("8.5", &metadata);
        assert_eq!(php, PhpLine::Served("8.5"));

        let plan = plan_with_php(php);
        assert_eq!(plan.php_install.as_deref(), Some("8.5"));
        assert_eq!(plan.blocked, None);
        assert!(!plan.is_empty());
        assert!(plan.require_consent(false).is_err());
        assert!(plan.require_consent(true).is_ok());
    }

    #[test]
    fn a_php_version_the_platform_serves_no_build_of_blocks_the_way_back() {
        // Nothing could serve the project natively: the switch is refused
        // whatever the developer validated, before anything moves.
        let metadata = php_metadata();
        let php = PhpLine::missing("9.0", &metadata);
        assert_eq!(php, PhpLine::Unserved("9.0"));

        let plan = plan_with_php(php);
        assert_eq!(plan.php_install, None);
        assert_eq!(
            plan.blocked,
            Some(NativePlanBlock::PhpUnavailable {
                version: "9.0".to_string()
            })
        );
        assert!(!plan.is_empty());
        assert!(matches!(
            plan.require_consent(true),
            Err(ServiceError::PhpUnavailableNatively { version }) if version == "9.0"
        ));
    }

    #[test]
    fn a_php_version_past_its_end_of_life_blocks_the_way_back_for_good() {
        // A line still listed past its end of life is one the install
        // refuses, and no build will come: the refusal says so, rather than
        // telling the developer to wait for one.
        let metadata = php_metadata();
        let php = PhpLine::missing("8.1", &metadata);
        assert_eq!(php, PhpLine::EndOfLife("8.1"));

        let plan = plan_with_php(php);
        assert_eq!(plan.php_install, None);
        assert_eq!(
            plan.blocked,
            Some(NativePlanBlock::PhpEndOfLife {
                version: "8.1".to_string()
            })
        );
        assert!(matches!(
            plan.require_consent(true),
            Err(ServiceError::PhpEndOfLifeNatively { version }) if version == "8.1"
        ));
    }
    #[test]
    fn two_new_members_never_claim_the_same_port() {
        let derived = laravel("DB_CONNECTION=mariadb\nDB_PORT=6379\nCACHE_STORE=redis\nREDIS_PORT=6379\n");
        let plan = build_plan(&NativePlanInputs {
            derived: &derived,
            installed: &[],
            deposited_database: None,
            deposited_cache: None,
            copy_due: CopyDue::default(),
            metadata: &macos_metadata(),
            typesense_available: true,
            garage_available: true,
            php: PhpLine::Installed,
        });
        let ports: Vec<_> = plan.installs.iter().map(|install| install.port).collect();
        assert_eq!(ports, [6379, 6380]);
        assert_eq!(plan.env_writes, [EnvWrite {key:"REDIS_PORT".into(),value:"6380".into(),port:6380}]);
    }
}
