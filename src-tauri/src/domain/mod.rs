//! Domain layer - business logic and domain models.
//!
//! This module contains all domain code organized by bounded contexts:
//! - `dns` - DNS zone and record management across providers
//! - `vps` - VPS provisioning and server lifecycle
//! - `integrations` - Cloud integration credentials and capabilities
//! - `services` - Local service management (PHP, Caddy, Node, etc.)
//! - `projects` - Project management and directory watching

pub mod dns;
pub mod integrations;
pub mod projects;
pub mod services;
pub mod vps;
// pub mod deployment; // TODO: future
