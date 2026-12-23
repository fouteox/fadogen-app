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
use crate::domain::services::mode::env_services::{DerivedDatabase, DerivedServices, PortKey};
use crate::domain::services::mode::native_link;
use crate::domain::services::php::model::{PhpVersionMeta, serves_install};
use crate::domain::units::catalog::{CacheEngine, CachePrefixes, DatabaseEngine};

mod members;
use members::highest_served_major;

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
    /// The ports a process of this machine listens on, Fadogen's or not:
    /// an instance is never installed where it could not start, nor where a
    /// copy would reach another server.
    pub listening: &'a std::collections::BTreeSet<u16>,
    /// The databases the other native projects address.
    pub neighbours: &'a [NeighbourDatabase],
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

/// The database another project running natively names in its `.env`. A
/// native instance is shared and nothing but the name tells two projects'
/// databases apart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NeighbourDatabase {
    pub project: String,
    pub engine: DatabaseEngine,
    pub port: u16,
    pub database: String,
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
    /// Other native projects address the very database this one comes back
    /// to: the copy replaces it for them too, what they wrote in it since
    /// this project left only surviving in the backup.
    SharedDatabase {
        service: ServiceType,
        database: String,
        projects: Vec<String>,
    },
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
    /// The native instances the project comes back to, by service id: each
    /// has to run before the `.env` names it and before its data is copied.
    /// Not the developer's business, a stopped one is simply started.
    #[serde(skip)]
    pub instances: Vec<String>,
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
    members::plan(inputs, &mut plan);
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
mod tests;
