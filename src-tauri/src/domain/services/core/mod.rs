//! Shared abstractions for all services.
//!
//! Contains process management, port checking, version utilities,
//! and repository macros used across service modules.

pub mod auto_start;
pub mod bundled;
pub mod companion;
pub(crate) mod companion_repo;
mod credentials;
pub mod fallback;
pub mod installable;
pub mod markers;
pub mod port_check;
pub mod ports;
pub mod process;
mod service_id;
pub(crate) mod singleton_repo;
pub(crate) mod supervised;
pub mod version;
pub(crate) mod version_repo;
pub mod versioned_runtime;

pub use credentials::ServiceCredentials;
pub use service_id::{ServiceId, expected_exe_pattern};
