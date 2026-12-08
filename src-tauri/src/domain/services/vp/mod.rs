//! Vite+ (vp) integration for Node.js version management.
//!
//! Delegates Node.js installation and version switching to the `vp` CLI tool.
//! vp manages its own downloads, shims, and `.node-version` support.

pub mod locate;
pub mod model;
pub mod release;
pub mod service;
pub mod watcher;
