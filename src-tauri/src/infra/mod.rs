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
pub mod catalogue;
pub mod command;
pub mod db;
pub mod dns;
pub mod download;
pub mod error;
pub mod files;
pub mod http;
pub mod keychain;
pub mod paths;
pub mod pe;
pub mod pid;
#[cfg(target_os = "linux")]
pub mod pkexec;
pub mod podman;
pub mod ssh;
#[cfg(windows)]
pub mod windows_services;

pub use archive::{
    archive_extension_from_filename, extract_archive, extract_single_file_tar_gz, set_executable,
};
pub use catalogue::{fetch_catalogue, fetch_platform_catalogue};
pub use db::now_rfc3339;
pub use download::{
    BINARIES_BASE_URL, DOWNLOAD_TIMEOUT, DownloadProgress, EmittingInstallParams,
    binary_download_url, install_with_events, temp_archive_path, verify_binary_created,
};
pub use http::{create_download_client, fetch_json};
