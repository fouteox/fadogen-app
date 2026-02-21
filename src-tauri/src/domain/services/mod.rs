//! Local services management context.
//!
//! Provides abstractions for managing local development services
//! like PHP-FPM, Caddy, Node.js, databases, etc.

pub mod common;
mod metadata;
mod process;
mod service_id;
pub mod version_markers;
pub(crate) mod version_repo;
pub mod version_utils;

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
pub mod ports;
pub mod reverb;
pub mod singleton_repo;
pub mod startup;
pub mod traefik;
pub mod typesense;

pub use service_id::ServiceId;

pub use bun::BunMetadata;
pub use cloudflared::RunningTunnel;
pub use composer::ComposerMetadata;
pub use datastore::ServicesMetadata;
pub use metadata::fetch_all_metadata;
pub use node::NodeMetadata;
pub use php::PhpVersionMeta;
pub use startup::auto_start_services;
