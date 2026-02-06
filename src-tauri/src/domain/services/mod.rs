//! Local services management context.
//!
//! Provides abstractions for managing local development services
//! like PHP-FPM, Caddy, Node.js, databases, etc.

mod metadata;
mod process;
mod service_id;

pub mod bun;
pub mod caddy;
pub mod cloudflared;
pub mod composer;
pub mod datastore;
pub mod fallback;
pub mod garage;
pub mod mailpit;
pub mod mode;
pub mod node;
pub mod php;
pub mod port_check;
pub mod reverb;
pub mod startup;
pub mod traefik;
pub mod typesense;

pub use service_id::ServiceId;

pub use bun::BunMetadata;
pub use composer::ComposerMetadata;
pub use datastore::ServicesMetadata;
pub use garage::{GarageMetadata, RunningGarage};
pub use mailpit::RunningMailpit;
pub use metadata::fetch_all_metadata;
pub use node::NodeMetadata;
pub use php::PhpVersionMeta;
pub use reverb::{ReverbMetadata, RunningReverb};
pub use startup::auto_start_services;
pub use typesense::{RunningTypesense, TypesenseMetadata};
pub use cloudflared::RunningTunnel;

// Re-export for future use (Phase 4+)
#[allow(unused_imports)]
pub use process::{ProcessManager, RunningProcess, ServiceError};
