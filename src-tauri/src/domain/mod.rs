//! Domain layer - business logic and domain models.
//!
//! This module contains all domain code organized by bounded contexts:
//! - `blob` - User data blob management (sync, team repos)
//! - `dns01` - DNS-01 providers and their derivation from a zone's NS records
//! - `integrations` - Cloud integration credentials and capabilities
//! - `identity` - Age keypair management for encryption
//! - `services` - Local service management (PHP, Caddy, Node, etc.)
//! - `projects` - Project management and directory watching
//! - `settings` - Application configuration management
//! - `units` - Quadlet Unit model and rendering (pure)

pub mod blob;
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "the DNS-01 opt-in of #260 and #261 consumes it")
)]
pub mod dns01;
pub mod github;
pub mod ide;
pub mod identity;
pub mod integrations;
pub mod projects;
pub mod servers;
pub mod services;
pub mod settings;
pub mod shell;
pub mod teams;
pub mod units;
