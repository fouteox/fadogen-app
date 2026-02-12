//! Node.js version management module.
//!
//! Handles:
//! - Extraction of bundled Node.js archive at first launch
//! - Download of additional Node.js versions
//! - Version management (install, remove, set default)

pub mod commands;
pub mod download;
pub mod model;
pub mod repository;
pub mod service;

pub use commands::*;
pub use download::ensure_bundled_node_extracted;
pub use model::NodeMetadata;
pub use service::NodeService;
