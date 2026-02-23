//! Local services management context.
//!
//! Provides abstractions for managing local development services
//! like PHP-FPM, Caddy, Node.js, databases, etc.

pub mod error;

pub mod bun;
pub mod caddy;
pub mod cloudflared;
pub mod composer;
pub mod core;
pub mod datastore;
pub mod garage;
pub mod mailpit;
pub mod mode;
pub mod node;
pub mod php;
pub mod reverb;
pub mod singleton;
pub mod traefik;
pub mod typesense;

pub use core::ServiceId;

pub use bun::BunMetadata;
pub use composer::ComposerMetadata;
pub use datastore::ServicesMetadata;
pub use node::NodeMetadata;
pub use php::PhpVersionMeta;
