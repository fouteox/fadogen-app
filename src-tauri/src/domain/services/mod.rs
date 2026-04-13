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
pub mod orchestration;
pub mod php;
pub mod reverb;
pub mod singleton;
pub mod traefik;
pub mod typesense;
pub mod vp;

pub use core::ServiceId;
