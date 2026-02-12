//! Typesense domain models.

use crate::domain::services::common::{RunningSingleton, ServiceStatusResponse, SingletonConfig};
use serde::{Deserialize, Serialize};

/// Default Typesense port.
pub const TYPESENSE_DEFAULT_PORT: u16 = 8108;

/// Fixed API key for Typesense (same for all installations).
/// Used for local development only.
pub const TYPESENSE_API_KEY: &str = "fadogen-typesense-key";

pub type TypesenseStatusResponse = ServiceStatusResponse<TypesenseConfig>;
pub type RunningTypesense = RunningSingleton;

/// Typesense configuration stored in database.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TypesenseConfig {
    pub version: String,
    pub port: u16,
    pub auto_start: bool,
    pub installed_at: String,
}

impl SingletonConfig for TypesenseConfig {
    fn version(&self) -> &str {
        &self.version
    }
    fn port(&self) -> u16 {
        self.port
    }
    fn auto_start(&self) -> bool {
        self.auto_start
    }
}
