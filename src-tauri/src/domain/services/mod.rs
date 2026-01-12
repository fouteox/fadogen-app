//! Local services management context.
//!
//! Provides abstractions for managing local development services
//! like PHP-FPM, Caddy, Node.js, databases, etc.

mod process;
pub mod caddy;
pub mod php;

// Re-export for future use (Phase 4+)
#[allow(unused_imports)]
pub use process::{ProcessManager, RunningProcess, ServiceError};

// Future service implementations
// pub mod node;
// pub mod databases;
