//! Team management domain.
//!
//! Teams group integrations, servers, and members together.

pub mod error;

pub mod blob_lock;
pub mod control;
pub mod crdt;
pub mod crypto;
pub mod envelope;
pub mod invite;
pub mod model;
pub mod repository;
pub mod service;
pub mod sync;
