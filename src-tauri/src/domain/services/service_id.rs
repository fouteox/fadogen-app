//! Unified identifier for non-datastore services.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

/// Identifier for managed non-datastore services (Caddy, Mailpit, etc.).
/// For datastore services (databases/caches), use `datastore::ServiceType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ServiceId {
    Caddy,
    Garage,
    Mailpit,
    Reverb,
    Traefik,
    Typesense,
}

impl ServiceId {
    /// Returns the string representation used in file paths and IDs.
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Caddy => "caddy",
            Self::Garage => "garage",
            Self::Mailpit => "mailpit",
            Self::Reverb => "reverb",
            Self::Traefik => "traefik",
            Self::Typesense => "typesense",
        }
    }

    /// Returns the display name for the service.
    pub const fn display_name(&self) -> &'static str {
        match self {
            Self::Caddy => "Caddy",
            Self::Garage => "Garage",
            Self::Mailpit => "Mailpit",
            Self::Reverb => "Reverb",
            Self::Traefik => "Traefik",
            Self::Typesense => "Typesense",
        }
    }

    /// Returns the event name for log streaming.
    pub const fn log_event(&self) -> &'static str {
        match self {
            Self::Caddy => "caddy:log",
            Self::Garage => "garage:log",
            Self::Mailpit => "mailpit:log",
            Self::Reverb => "reverb:log",
            Self::Traefik => "traefik:log",
            Self::Typesense => "typesense:log",
        }
    }

    /// Returns the expected executable name for orphan detection.
    pub const fn expected_exe(&self) -> &'static str {
        match self {
            Self::Caddy => "caddy",
            Self::Garage => "garage",
            Self::Mailpit => "mailpit",
            Self::Reverb => "php", // Reverb runs via PHP artisan
            Self::Traefik => "traefik",
            Self::Typesense => "typesense-server",
        }
    }
}

impl fmt::Display for ServiceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

impl FromStr for ServiceId {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_lowercase().as_str() {
            "caddy" => Ok(Self::Caddy),
            "garage" => Ok(Self::Garage),
            "mailpit" => Ok(Self::Mailpit),
            "reverb" => Ok(Self::Reverb),
            "traefik" => Ok(Self::Traefik),
            "typesense" => Ok(Self::Typesense),
            _ => Err(format!("Unknown service: {}", s)),
        }
    }
}
