//! Development mode management.
//!
//! Handles switching between the Native mode (every service runs directly on
//! the machine) and the Container mode (everything runs in Podman containers,
//! except the Proxy local which stays native in both modes), and detects
//! whether the Engine makes the Container mode available on this machine.

pub mod database;
pub mod engine;
pub mod env_services;
pub mod images;
pub mod machine;
pub mod manager;
pub mod model;
pub mod octane;
pub mod probe;
pub mod projects;
pub mod units;

pub use engine::Platform;
pub use manager::get_current_mode;
