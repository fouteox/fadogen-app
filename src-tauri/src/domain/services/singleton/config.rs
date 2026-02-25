//! Singleton service configuration traits and standard config.

use serde::{Deserialize, Serialize};

/// Common accessors for singleton service configurations.
pub trait SingletonConfig: Clone + Serialize + Send + Sync {
    fn version(&self) -> &str;
    fn port(&self) -> u16;
    fn auto_start(&self) -> bool;
}

/// Standard configuration for singleton services with the 4-column schema
/// (version, port, auto_start, installed_at). Used by Reverb and Typesense.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct StandardSingletonConfig {
    pub version: String,
    pub port: u16,
    pub auto_start: bool,
    pub installed_at: String,
}

impl SingletonConfig for StandardSingletonConfig {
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
