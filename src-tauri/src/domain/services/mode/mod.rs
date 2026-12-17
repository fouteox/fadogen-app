//! Development mode management.
//!
//! Each project carries its own mode (ADR 0025) and both run side by side:
//! this module drives one project between Native, Container switched off and
//! Container switched on, and detects whether the Engine makes the Container
//! mode available on this machine.

pub mod boot;
pub mod cache_copy;
pub mod cache_prefixes;
#[cfg(test)]
mod copy_bench;
pub mod copy_due;
mod copy_files;
pub mod copy_witness;
pub mod data_copy;
pub mod database;
pub(crate) mod deposit;
pub mod drive_transport;
pub mod engine;
pub mod env_services;
pub mod garage_member;
pub mod images;
pub mod linger;
pub mod machine;
pub mod manager;
pub mod markers;
pub mod member_owed;
mod member_wait;
pub mod model;
pub mod native_link;
pub mod native_plan;
pub mod network_online;
pub mod octane;
pub mod path_caches;
pub mod probe;
pub mod projects;
pub mod schema_dump;
pub mod serving;
pub mod status;
pub mod units;
pub mod user_mode_networking;

pub use engine::Platform;
