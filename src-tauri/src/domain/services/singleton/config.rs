//! Singleton service configuration traits and standard config.

use super::types::ServiceMetadata;
use serde::{Deserialize, Serialize};

/// Common accessors for singleton service configurations.
pub trait SingletonConfig: Clone + Serialize + Send + Sync {
    fn version(&self) -> &str;
    /// SHA256 checksum of the successfully installed archive.
    fn archive_sha256(&self) -> &str;
    fn port(&self) -> u16;
    fn auto_start(&self) -> bool;

    /// Checks whether the published version or its archive has changed.
    fn has_update(&self, metadata: &ServiceMetadata) -> bool {
        self.version() != metadata.latest || self.archive_sha256() != metadata.sha256
    }
}

/// Standard configuration for singleton services with the 5-column schema
/// (version, archive_sha256, port, auto_start, installed_at). Used by Reverb
/// and Typesense.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct StandardSingletonConfig {
    pub version: String,
    pub archive_sha256: String,
    pub port: u16,
    pub auto_start: bool,
    pub installed_at: String,
}

impl SingletonConfig for StandardSingletonConfig {
    fn version(&self) -> &str {
        &self.version
    }
    fn archive_sha256(&self) -> &str {
        &self.archive_sha256
    }
    fn port(&self) -> u16 {
        self.port
    }
    fn auto_start(&self) -> bool {
        self.auto_start
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INSTALLED_SHA256: &str =
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const REPACKAGED_SHA256: &str =
        "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    fn installed() -> StandardSingletonConfig {
        StandardSingletonConfig {
            version: "1.10.2".into(),
            archive_sha256: INSTALLED_SHA256.into(),
            port: 8080,
            auto_start: true,
            installed_at: "2026-09-27T00:00:00Z".into(),
        }
    }

    fn published(latest: &str, sha256: &str) -> ServiceMetadata {
        ServiceMetadata {
            latest: latest.into(),
            sha256: sha256.into(),
            filename: "reverb-test.tar.gz".into(),
        }
    }

    #[test]
    fn a_repackaged_archive_at_the_same_version_is_an_update() {
        assert!(installed().has_update(&published("1.10.2", REPACKAGED_SHA256)));
    }

    #[test]
    fn a_newer_version_is_an_update() {
        assert!(installed().has_update(&published("1.10.3", INSTALLED_SHA256)));
    }

    #[test]
    fn the_installed_archive_is_not_an_update() {
        assert!(!installed().has_update(&published("1.10.2", INSTALLED_SHA256)));
    }
}
