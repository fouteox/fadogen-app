//! Cloud integrations management context.
//!
//! Handles cloud service credentials and capabilities.
//! Credentials are stored securely via the OS keychain.

mod commands;
pub mod credentials;
mod model;

pub use commands::*;

// Re-export for future phases (DNS, VPS providers)
#[allow(unused_imports)]
pub use model::{AuthMethod, Integration, IntegrationCapability, IntegrationType};
