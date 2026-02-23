//! Typesense domain models.

use crate::domain::services::singleton::{ServiceStatusResponse, StandardSingletonConfig};

/// Default Typesense port.
pub const TYPESENSE_DEFAULT_PORT: u16 = 8108;

/// Fixed API key for Typesense (same for all installations).
/// Used for local development only.
pub const TYPESENSE_API_KEY: &str = "fadogen-typesense-key";

pub type TypesenseConfig = StandardSingletonConfig;
pub type TypesenseStatusResponse = ServiceStatusResponse<TypesenseConfig>;
