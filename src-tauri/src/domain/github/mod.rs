//! Personal GitHub token management.
//!
//! Unlike team integrations stored in encrypted blobs, the GitHub PAT
//! is personal and stored in the OS keychain.

pub(crate) mod service;
