//! Shared abstractions for all services.
//!
//! Contains process management, port checking, version utilities,
//! and repository macros used across service modules.

pub mod fallback;
pub mod markers;
pub mod port_check;
pub mod ports;
pub mod process;
mod service_id;
pub(crate) mod singleton_repo;
pub mod version;
pub(crate) mod version_repo;

pub use service_id::ServiceId;
