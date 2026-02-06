//! Projects management context.
//!
//! Handles local project CRUD, directory watching, and auto-discovery.
//! Projects are PHP/JS projects detected from watched directories.

mod commands;
mod model;
pub mod repository;
mod service;
pub mod versions_file;
mod watcher;

pub use commands::*;
pub use model::Project;
pub use service::ProjectService;
pub use watcher::{restore_watchers_on_startup, WatcherHandle};
