//! Infrastructure layer - technical concerns and external dependencies.
//!
//! This module contains all infrastructure code that deals with:
//! - Database access and migrations
//! - File system paths resolution (sandbox-aware)
//! - Process ID file management
//! - HTTP client for downloads
//! - Archive extraction (tar.gz, zip)
//! - Download utilities with progress tracking

pub mod archive;
pub mod bundled;
pub mod cache;
pub mod command;
pub mod db;
pub mod dns;
pub mod download;
pub mod error;
pub mod http;
pub mod keychain;
pub mod paths;
pub mod pid;
#[cfg(target_os = "linux")]
pub mod pkexec;

pub use archive::{archive_extension_from_filename, extract_archive, set_executable};
pub use db::now_rfc3339;
pub use download::{
    BINARIES_BASE_URL, DOWNLOAD_TIMEOUT, download_extract_cleanup, download_with_progress,
    spawn_extract_cleanup, verify_sha256,
};
pub use http::{create_download_client, fetch_json};
