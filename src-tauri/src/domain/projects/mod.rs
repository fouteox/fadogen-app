//! Projects management context.
//!
//! Handles local project CRUD, directory watching, and auto-discovery.
//! Watched directories supply projects before their runtime is known.

pub mod container_port;
pub mod error;
pub mod generation;
pub mod model;
pub mod repository;
pub mod runtime;
pub mod service;
pub mod versions_file;
pub mod watcher;

pub use model::{DevMode, Project};
pub use runtime::ProjectRuntime;
pub use service::ProjectService;
pub use watcher::{WatcherHandle, restore_watchers_on_startup};
