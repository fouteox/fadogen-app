//! Projects management context.
//!
//! Handles local project CRUD, directory watching, and auto-discovery.
//! Projects are PHP/JS projects detected from watched directories.

pub mod container_port;
mod discovery;
pub mod error;
mod gates;
pub mod generation;
pub mod listing;
pub mod manual;
pub mod model;
pub mod processes;
mod recognition;
pub mod repository;
pub mod server;
pub mod service;
pub mod toolchains;
pub mod trusted_proxy;
pub mod versions_file;
pub mod watcher;

pub use gates::ProjectGates;
pub use model::{DevMode, Project};
pub use service::ProjectService;
pub use watcher::{WatcherHandle, restore_watchers_on_startup};
