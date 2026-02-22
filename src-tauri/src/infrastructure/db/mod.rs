//! Database access layer — pool initialization and migrations.

mod pool;

pub use pool::{init, now_rfc3339};
