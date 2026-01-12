//! DNS management context.
//!
//! Provides a unified interface for managing DNS zones and records
//! across multiple providers (Cloudflare, DigitalOcean, Hetzner, etc.).

mod error;
mod model;
mod provider;

pub use error::DnsError;
pub use model::{CreateRecordRequest, DnsRecord, DnsRecordType, DnsZone, RecordFilters};
pub use provider::DnsProvider;

// Provider implementations will be added in Phase 6
// pub mod providers;
