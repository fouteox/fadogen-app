//! Infrastructure layer - technical concerns and external dependencies.
//!
//! This module contains all infrastructure code that deals with:
//! - Database access and migrations
//! - File system paths resolution (sandbox-aware)
//! - Process ID file management
//! - HTTP client with retry logic

pub mod db;
pub mod http;
pub mod paths;
pub mod pid;
