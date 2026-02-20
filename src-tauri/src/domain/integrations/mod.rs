//! Cloud integrations management context.
//!
//! Handles cloud provider credentials and validation.
//! Credentials are stored in the encrypted team blob.

mod commands;
pub mod credentials;
pub mod model;
pub(crate) mod providers;
pub mod service;
mod validation;

pub use commands::*;
