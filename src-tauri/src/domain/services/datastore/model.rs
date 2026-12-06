//! Data models for datastore services (databases and caches).

use crate::domain::services::core::ServiceCredentials;
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;
use std::process::Child;
use std::str::FromStr;

/// Category of datastore service.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum ServiceCategory {
    Database,
    Cache,
}

/// Type of datastore service (database or cache).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type, sqlx::Type,
)]
#[serde(rename_all = "lowercase")]
#[sqlx(rename_all = "lowercase")]
pub enum ServiceType {
    MariaDB,
    MySQL,
    PostgreSQL,
    Redis,
    Valkey,
}

impl ServiceType {
    /// Returns the display name for the service type.
    pub fn display_name(&self) -> &'static str {
        match self {
            Self::MariaDB => "MariaDB",
            Self::MySQL => "MySQL",
            Self::PostgreSQL => "PostgreSQL",
            Self::Redis => "Redis",
            Self::Valkey => "Valkey",
        }
    }

    /// Returns true if this is a database service.
    pub fn is_database(&self) -> bool {
        matches!(self, Self::MariaDB | Self::MySQL | Self::PostgreSQL)
    }

    /// Returns true if this is a cache service.
    pub fn is_cache(&self) -> bool {
        matches!(self, Self::Redis | Self::Valkey)
    }

    /// Returns the category of this service type.
    pub fn category(&self) -> ServiceCategory {
        if self.is_database() {
            ServiceCategory::Database
        } else {
            ServiceCategory::Cache
        }
    }

    /// Returns the default TCP port for this service type.
    pub fn default_port(&self) -> u16 {
        match self {
            Self::MariaDB | Self::MySQL => 3306,
            Self::PostgreSQL => 5432,
            Self::Redis | Self::Valkey => 6379,
        }
    }

    /// Returns the relative path to the primary executable within the binary directory.
    #[cfg(not(windows))]
    pub fn primary_executable(&self) -> &'static str {
        match self {
            Self::MariaDB => "bin/mariadbd",
            Self::MySQL => "bin/mysqld",
            Self::PostgreSQL => "bin/postgres",
            Self::Redis => "bin/redis-server",
            Self::Valkey => "bin/valkey-server",
        }
    }

    #[cfg(windows)]
    pub fn primary_executable(&self) -> &'static str {
        match self {
            Self::MariaDB => "bin/mariadbd.exe",
            Self::MySQL => "bin/mysqld.exe",
            Self::PostgreSQL => "bin/postgres.exe",
            // Redis/Valkey Windows builds have binaries at root, not in bin/
            Self::Redis => "redis-server.exe",
            Self::Valkey => "valkey-server.exe",
        }
    }

    /// Returns the string representation used in file paths and IDs.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::MariaDB => "mariadb",
            Self::MySQL => "mysql",
            Self::PostgreSQL => "postgresql",
            Self::Redis => "redis",
            Self::Valkey => "valkey",
        }
    }
}

impl fmt::Display for ServiceType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

impl FromStr for ServiceType {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_lowercase().as_str() {
            "mariadb" => Ok(Self::MariaDB),
            "mysql" => Ok(Self::MySQL),
            "postgresql" | "postgres" => Ok(Self::PostgreSQL),
            "redis" => Ok(Self::Redis),
            "valkey" => Ok(Self::Valkey),
            _ => Err(format!("Unknown service type: {}", s)),
        }
    }
}

/// Represents an installed datastore version.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServiceVersion {
    /// Unique identifier: "{service_type}-{major}" (e.g., "mariadb-10").
    pub id: String,
    /// Type of service.
    pub service_type: ServiceType,
    /// Major version (e.g., "10", "8", "17").
    pub major: String,
    /// Full version (e.g., "10.11.14", "8.0.40", "17.2").
    pub minor: String,
    /// SHA256 checksum of the successfully installed archive.
    pub archive_sha256: String,
    /// TCP port for the service.
    pub port: u16,
    /// Auto-start when app launches.
    pub auto_start: bool,
    /// Installation timestamp (RFC 3339).
    pub installed_at: String,
}

impl ServiceVersion {
    /// Creates a new service version.
    pub fn new(
        service_type: ServiceType,
        major: impl Into<String>,
        minor: impl Into<String>,
        archive_sha256: impl Into<String>,
        port: u16,
    ) -> Self {
        let major = major.into();
        Self {
            id: format!("{}-{}", service_type.as_str(), major),
            service_type,
            major,
            minor: minor.into(),
            archive_sha256: archive_sha256.into(),
            port,
            auto_start: true,
            installed_at: crate::infra::now_rfc3339(),
        }
    }

    /// Creates the service ID from type and major version.
    pub fn make_id(service_type: ServiceType, major: &str) -> String {
        format!("{}-{}", service_type.as_str(), major)
    }

    /// Checks whether the published version or its archive has changed.
    pub fn has_update(&self, metadata: &ServiceVersionMeta) -> bool {
        self.minor != metadata.latest || self.archive_sha256 != metadata.sha256
    }
}

/// Service version info with runtime status for frontend display.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ServiceVersionInfo {
    /// Unique identifier.
    pub id: String,
    /// Type of service.
    pub service_type: ServiceType,
    /// Category of service.
    pub category: ServiceCategory,
    /// Display name (e.g., "MariaDB").
    pub display_name: String,
    /// Major version.
    pub major: String,
    /// Installed minor version.
    pub minor: String,
    /// TCP port.
    pub port: u16,
    /// Auto-start enabled.
    pub auto_start: bool,
    /// Current runtime status.
    pub status: ServiceStatus,
    /// Installation timestamp.
    pub installed_at: String,
    /// Latest available minor version from server.
    pub latest_minor: Option<String>,
    /// True if an update is available.
    pub update_available: bool,
    /// The day upstream support of this major ended, once it has: the
    /// version receives no update anymore. `None` while it is supported.
    #[specta(type = Option<String>)]
    pub support_ended_on: Option<NaiveDate>,
}

impl ServiceVersionInfo {
    /// Creates a new service version info from a service version, judging
    /// its end of support against `today`.
    pub fn from_version(
        version: ServiceVersion,
        status: ServiceStatus,
        metadata: Option<&ServiceVersionMeta>,
        today: NaiveDate,
    ) -> Self {
        let update_available = metadata.is_some_and(|metadata| version.has_update(metadata));
        let support_ended_on = metadata.and_then(|metadata| metadata.support_ended_on(today));
        Self {
            id: version.id,
            display_name: version.service_type.display_name().to_string(),
            service_type: version.service_type,
            category: version.service_type.category(),
            major: version.major,
            minor: version.minor,
            port: version.port,
            auto_start: version.auto_start,
            status,
            installed_at: version.installed_at,
            latest_minor: metadata.map(|metadata| metadata.latest.clone()),
            update_available,
            support_ended_on,
        }
    }
}

/// Runtime status of a service.
///
/// Transient variants (`Requested`, `Downloading`, `Extracting`, `Initializing`) are never
/// persisted, they are emitted during install/update and discarded once the operation completes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ServiceStatus {
    #[default]
    Stopped,
    Running,
    Error,
    /// Operation accepted, validation in progress.
    Requested,
    /// Binary archive is being downloaded.
    Downloading,
    /// Archive is being extracted.
    Extracting,
    /// Data directory is being initialized.
    Initializing,
}

/// Tracks a running datastore process.
pub struct RunningService {
    /// The child process.
    pub child: Child,
    /// Process ID.
    pub pid: u32,
    /// Service type.
    pub service_type: ServiceType,
    /// Major version.
    pub major: String,
    /// TCP port used by this service.
    pub port: u16,
}

/// Metadata for a service version from the server.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct ServiceVersionMeta {
    /// Latest patch version (e.g., "10.11.14").
    pub latest: String,
    /// SHA256 checksum of the archive.
    pub sha256: String,
    /// Filename of the archive.
    pub filename: String,
    /// When upstream support of this major ends, as Homebrew announces it
    /// with the formula's deprecation date: `None` when nothing is announced.
    /// A major Homebrew stopped maintaining keeps its last archive, published
    /// with a date already past.
    #[serde(rename = "endOfLife")]
    #[specta(type = Option<String>)]
    pub end_of_life: Option<NaiveDate>,
}

impl ServiceVersionMeta {
    /// The day support ended, when it is `today` or earlier.
    pub fn support_ended_on(&self, today: NaiveDate) -> Option<NaiveDate> {
        self.end_of_life.filter(|ended| *ended <= today)
    }
}

/// Metadata for all services from the server.
/// Structure: { "mariadb": { "10": { latest, sha256, filename, endOfLife }, "11": {...} }, ... }
pub type ServicesMetadata = HashMap<String, HashMap<String, ServiceVersionMeta>>;

/// Available service version for frontend display.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AvailableServiceVersion {
    /// Service type.
    pub service_type: ServiceType,
    /// Category of service.
    pub category: ServiceCategory,
    /// Display name.
    pub display_name: String,
    /// Major version.
    pub major: String,
    /// Latest available version.
    pub latest: String,
    /// Whether this version is already installed.
    pub is_installed: bool,
}

impl ServiceType {
    /// Returns the default credentials for this service type at the given port.
    pub fn default_credentials(&self, port: u16) -> ServiceCredentials {
        let port_str = port.to_string();

        let env_vars = match self {
            Self::MariaDB | Self::MySQL | Self::PostgreSQL => {
                let connection = match self {
                    Self::MariaDB => "mariadb",
                    Self::MySQL => "mysql",
                    Self::PostgreSQL => "pgsql",
                    Self::Redis | Self::Valkey => unreachable!(),
                };
                // No DB_DATABASE here: the database is per-project, derived
                // from the project's hostname slug at creation, a service
                // has no database of its own to advertise.
                vec![
                    ("DB_CONNECTION", connection.into()),
                    ("DB_HOST", "127.0.0.1".into()),
                    ("DB_PORT", port_str),
                    ("DB_USERNAME", "root".into()),
                    ("DB_PASSWORD", String::new()),
                ]
            }
            Self::Redis | Self::Valkey => vec![
                ("REDIS_HOST", "127.0.0.1".into()),
                ("REDIS_PORT", port_str),
                ("REDIS_PASSWORD", String::new()),
            ],
        };

        ServiceCredentials::from_env_values(env_vars)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn published(end_of_life: &str) -> ServiceVersionMeta {
        serde_json::from_str(&format!(
            r#"{{"latest": "14.25", "sha256": "a", "filename": "postgresql-14.25.tar.gz",
                "deps": "d"{end_of_life}}}"#
        ))
        .unwrap()
    }

    fn day(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    #[test]
    fn the_published_end_of_life_is_read_as_a_date_null_or_absent() {
        assert_eq!(
            published(r#", "endOfLife": "2025-11-12""#).end_of_life,
            Some(day(2025, 11, 12))
        );
        assert_eq!(published(r#", "endOfLife": null"#).end_of_life, None);
        assert_eq!(published("").end_of_life, None);
    }

    #[test]
    fn a_malformed_end_of_life_is_refused() {
        let malformed = serde_json::from_str::<ServiceVersionMeta>(
            r#"{"latest": "14.25", "sha256": "a", "filename": "f", "endOfLife": "soon"}"#,
        );
        assert!(malformed.is_err());
    }

    #[test]
    fn support_ends_on_the_announced_day_and_not_before() {
        let meta = published(r#", "endOfLife": "2027-11-11""#);
        assert_eq!(meta.support_ended_on(day(2027, 11, 10)), None);
        assert_eq!(
            meta.support_ended_on(day(2027, 11, 11)),
            Some(day(2027, 11, 11))
        );
        assert_eq!(
            meta.support_ended_on(day(2028, 1, 1)),
            Some(day(2027, 11, 11))
        );
        assert_eq!(published("").support_ended_on(day(2999, 1, 1)), None);
    }

    #[test]
    fn the_frontend_receives_the_end_of_life_as_an_iso_date() {
        let json = serde_json::to_value(published(r#", "endOfLife": "2025-11-12""#)).unwrap();
        assert_eq!(json["endOfLife"], "2025-11-12");
    }
}
