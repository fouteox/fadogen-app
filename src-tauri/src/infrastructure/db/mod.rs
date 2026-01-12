//! Database access layer.
//!
//! Handles SQLite connection pool initialization and migrations.
//! Query helpers are provided here but domain-specific repositories
//! will be created in the domain layer.

mod pool;

pub use pool::*;
