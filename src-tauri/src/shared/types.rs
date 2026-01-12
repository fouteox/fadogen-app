//! Type-safe ID wrappers (newtypes) to prevent mixing different ID types.
//!
//! Using strong types for IDs prevents bugs like passing a ProjectId
//! where a ServerId is expected.

use serde::{Deserialize, Serialize};
use std::fmt;

/// Macro to generate ID newtypes with common implementations.
macro_rules! define_id {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub String);

        impl $name {
            /// Creates a new ID with a random UUID.
            pub fn new() -> Self {
                Self(uuid::Uuid::new_v4().to_string())
            }

            /// Creates an ID from an existing string.
            pub fn from_string(s: impl Into<String>) -> Self {
                Self(s.into())
            }

            /// Returns the ID as a string slice.
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}", self.0)
            }
        }

        impl From<String> for $name {
            fn from(s: String) -> Self {
                Self(s)
            }
        }

        impl From<&str> for $name {
            fn from(s: &str) -> Self {
                Self(s.to_string())
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                &self.0
            }
        }
    };
}

define_id!(
    /// Unique identifier for a local project.
    ProjectId
);

define_id!(
    /// Unique identifier for a deployed project.
    DeployedProjectId
);

define_id!(
    /// Unique identifier for a server.
    ServerId
);

define_id!(
    /// Unique identifier for a cloud integration.
    IntegrationId
);

define_id!(
    /// Unique identifier for a watched directory.
    WatchedDirectoryId
);

define_id!(
    /// Unique identifier for a DNS zone.
    ZoneId
);

define_id!(
    /// Unique identifier for a DNS record.
    RecordId
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_id_generation() {
        let id1 = ProjectId::new();
        let id2 = ProjectId::new();
        assert_ne!(id1, id2);
    }

    #[test]
    fn test_id_from_string() {
        let id = ProjectId::from_string("test-id");
        assert_eq!(id.as_str(), "test-id");
    }

    #[test]
    fn test_id_serialization() {
        let id = ProjectId::from_string("test-id");
        let json = serde_json::to_string(&id).unwrap();
        assert_eq!(json, "\"test-id\"");
    }

    #[test]
    fn test_id_deserialization() {
        let json = "\"test-id\"";
        let id: ProjectId = serde_json::from_str(json).unwrap();
        assert_eq!(id.as_str(), "test-id");
    }
}
