//! Domain layer - business logic and domain models.
//!
//! This module contains all domain code organized by bounded contexts:
//! - `blob` - User data blob management (sync, team repos)
//! - `dns` - DNS zone and record management across providers
//! - `vps` - VPS provisioning and server lifecycle
//! - `integrations` - Cloud integration credentials and capabilities
//! - `identity` - Age keypair management for encryption
//! - `services` - Local service management (PHP, Caddy, Node, etc.)
//! - `projects` - Project management and directory watching
//! - `settings` - Application configuration management

pub mod blob;
pub mod dns;
pub mod ide;
pub mod identity;
pub mod integrations;
pub mod projects;
pub mod services;
pub mod settings;
pub mod shell;
pub mod teams;
pub mod vps;
// pub mod deployment; // TODO: future
