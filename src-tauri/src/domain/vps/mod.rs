//! VPS provisioning context.
//!
//! Provides a unified interface for provisioning and managing VPS servers
//! across multiple cloud providers (DigitalOcean, Hetzner, Vultr, Linode).

mod error;
mod model;
mod provider;

pub use error::VpsError;
pub use model::{
    CreateServerRequest, ServerInfo, ServerProvisioningStatus, ServerRegion, ServerSize,
    ServerSpecs,
};
pub use provider::{Credentials, VpsProvider};

// Provider implementations will be added in Phase 7
// pub mod providers;
