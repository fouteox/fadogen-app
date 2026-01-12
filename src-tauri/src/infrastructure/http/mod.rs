//! HTTP client infrastructure with retry logic and error handling.

mod client;

// Re-export for when HttpClient is used (Phase 6+)
#[allow(unused_imports)]
pub use client::HttpClient;
