//! Identity domain - age keypair management for encryption.
//!
//! Provides generation, import, and verification of age encryption keys.
//! Private keys are stored securely in the OS keychain.

mod commands;
pub mod service;

pub use commands::*;
