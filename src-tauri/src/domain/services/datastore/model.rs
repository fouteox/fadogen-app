//! Data models for datastore services (databases and caches).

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

    /// Returns all service types.
    pub fn all() -> &'static [ServiceType] {
        &[
            Self::MariaDB,
            Self::MySQL,
            Self::PostgreSQL,
            Self::Redis,
            Self::Valkey,
        ]
    }

    /// Returns database types only.
    pub fn databases() -> &'static [ServiceType] {
        &[Self::MariaDB, Self::MySQL, Self::PostgreSQL]
    }

    /// Returns cache types only.
    pub fn caches() -> &'static [ServiceType] {
        &[Self::Redis, Self::Valkey]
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
        port: u16,
    ) -> Self {
        let major = major.into();
        Self {
            id: format!("{}-{}", service_type.as_str(), major),
            service_type,
            major,
            minor: minor.into(),
            port,
            auto_start: true,
            installed_at: crate::infra::now_rfc3339(),
        }
    }

    /// Creates the service ID from type and major version.
    pub fn make_id(service_type: ServiceType, major: &str) -> String {
        format!("{}-{}", service_type.as_str(), major)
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
}

impl ServiceVersionInfo {
    /// Creates a new service version info from a service version.
    pub fn from_version(version: ServiceVersion, status: ServiceStatus) -> Self {
        Self {
            id: version.id,
            display_name: version.service_type.display_name().to_string(),
            service_type: version.service_type,
            category: version.service_type.category(),
            major: version.major,
            minor: version.minor.clone(),
            port: version.port,
            auto_start: version.auto_start,
            status,
            installed_at: version.installed_at,
            latest_minor: None,
            update_available: false,
        }
    }

    /// Sets the latest minor version and update availability.
    pub fn with_latest(mut self, latest: Option<String>) -> Self {
        if let Some(ref latest_version) = latest {
            self.update_available = *latest_version != self.minor;
        }
        self.latest_minor = latest;
        self
    }
}

/// Runtime status of a service.
///
/// Transient variants (`Requested`, `Downloading`, `Extracting`, `Initializing`) are never
/// persisted — they are emitted during install/update and discarded once the operation completes.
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

impl RunningService {
    /// Returns the service ID.
    pub fn id(&self) -> String {
        ServiceVersion::make_id(self.service_type, &self.major)
    }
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
}

/// Metadata for all services from the server.
/// Structure: { "mariadb": { "10": { latest, sha256, filename }, "11": {...} }, ... }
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

/// Default credentials for a service, formatted for .env files.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ServiceCredentials {
    /// List of (key, value) pairs for environment variables.
    pub env_vars: Vec<(String, String)>,
    /// Pre-formatted string for copying to .env file.
    pub env_string: String,
}

impl ServiceType {
    /// Returns the default credentials for this service type at the given port.
    pub fn default_credentials(&self, port: u16) -> ServiceCredentials {
        let port_str = port.to_string();

        let env_vars: Vec<(String, String)> = if self.is_database() {
            let connection = match self {
                Self::MariaDB => "mariadb",
                Self::MySQL => "mysql",
                Self::PostgreSQL => "pgsql",
                _ => unreachable!(),
            };
            vec![
                ("DB_CONNECTION".into(), connection.into()),
                ("DB_HOST".into(), "127.0.0.1".into()),
                ("DB_PORT".into(), port_str),
                ("DB_DATABASE".into(), "laravel".into()),
                ("DB_USERNAME".into(), "root".into()),
                ("DB_PASSWORD".into(), String::new()),
            ]
        } else {
            vec![
                ("REDIS_HOST".into(), "127.0.0.1".into()),
                ("REDIS_PORT".into(), port_str),
                ("REDIS_PASSWORD".into(), String::new()),
            ]
        };

        let env_string = env_vars
            .iter()
            .map(|(k, v)| format!("{}={}", k, v))
            .collect::<Vec<_>>()
            .join("\n");

        ServiceCredentials {
            env_vars,
            env_string,
        }
    }
}
