//! Garage domain models.

use crate::domain::services::error::{Result, ServiceError};
use crate::domain::services::singleton::{ServiceStatusResponse, SingletonConfig};
use serde::{Deserialize, Serialize};

/// Default Garage S3 port.
pub const GARAGE_DEFAULT_S3_PORT: u16 = 3900;

/// S3 region Garage serves, written both into `garage.toml` and into the
/// `.env` of a project that stores on it.
pub const GARAGE_REGION: &str = "garage";

/// Name the fixed credentials are imported under, and the key the buckets
/// of generated projects are granted to.
pub const GARAGE_KEY_NAME: &str = "fadogen-garage-key";

/// Fixed credentials for Garage (same for all installations).
/// These are used for local development only.
pub const GARAGE_ACCESS_KEY_ID: &str = "GK6661646f67656e3067617261";
pub const GARAGE_SECRET_ACCESS_KEY: &str =
    "6661646f67656e67617261676573656372657430303030303030303030303030";

pub type GarageStatusResponse = ServiceStatusResponse<GarageConfig>;

/// Garage configuration stored in database.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GarageConfig {
    pub version: String,
    pub archive_sha256: String,
    pub s3_port: u16,
    pub auto_start: bool,
    pub is_initialized: bool,
    pub rpc_secret: String,
    pub installed_at: String,
}

impl SingletonConfig for GarageConfig {
    fn version(&self) -> &str {
        &self.version
    }
    fn archive_sha256(&self) -> &str {
        &self.archive_sha256
    }
    fn port(&self) -> u16 {
        self.s3_port
    }
    fn auto_start(&self) -> bool {
        self.auto_start
    }
}

impl GarageConfig {
    /// Derives the RPC and admin bind ports from the S3 port.
    ///
    /// Garage binds three adjacent ports (S3, S3+1 for RPC, S3+3 for admin).
    /// This is the single source of truth so the port-availability check and the
    /// generated `garage.toml` can never disagree, and it rejects out-of-range
    /// ports instead of overflowing `u16`.
    pub fn derived_ports(s3_port: u16) -> Result<(u16, u16)> {
        match (s3_port.checked_add(1), s3_port.checked_add(3)) {
            (Some(rpc_port), Some(admin_port)) => Ok((rpc_port, admin_port)),
            _ => Err(ServiceError::InvalidInput(format!(
                "Garage S3 port {s3_port} is too high to derive RPC/admin ports"
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derived_ports_are_adjacent() {
        assert_eq!(GarageConfig::derived_ports(3900).unwrap(), (3901, 3903));
    }

    #[test]
    fn derived_ports_reject_overflow() {
        // s3_port + 3 would overflow u16, must be a clean error, not a panic/wrap.
        assert!(GarageConfig::derived_ports(65534).is_err());
        assert!(GarageConfig::derived_ports(u16::MAX).is_err());
    }
}
