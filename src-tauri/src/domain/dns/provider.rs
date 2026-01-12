//! DNS provider trait - abstraction for DNS operations across providers.

use super::error::DnsError;
use super::model::{CreateRecordRequest, DnsRecord, DnsZone, RecordFilters};
use async_trait::async_trait;

/// Trait for DNS provider implementations.
///
/// Each DNS provider (Cloudflare, DigitalOcean, Hetzner, etc.) implements
/// this trait to provide a unified interface for DNS operations.
///
/// # Example
///
/// ```ignore
/// let provider = CloudflareDnsProvider::new();
/// let zones = provider.list_zones(&credentials).await?;
///
/// for zone in zones {
///     let records = provider.list_records(&credentials, &zone, RecordFilters::default()).await?;
///     println!("{}: {} records", zone.name, records.len());
/// }
/// ```
#[async_trait]
pub trait DnsProvider: Send + Sync {
    /// Returns the provider name for logging and error messages.
    fn name(&self) -> &'static str;

    /// Lists all DNS zones accessible with the given credentials.
    ///
    /// # Arguments
    /// * `credentials` - Provider-specific credentials (token, API key, etc.)
    ///
    /// # Returns
    /// A list of DNS zones the credentials have access to.
    async fn list_zones(&self, credentials: &Credentials) -> Result<Vec<DnsZone>, DnsError>;

    /// Lists DNS records in a zone with optional filtering.
    ///
    /// # Arguments
    /// * `credentials` - Provider-specific credentials
    /// * `zone` - The DNS zone to list records from
    /// * `filters` - Optional filters for record type, name, or content
    ///
    /// # Returns
    /// A list of DNS records matching the filters.
    async fn list_records(
        &self,
        credentials: &Credentials,
        zone: &DnsZone,
        filters: RecordFilters,
    ) -> Result<Vec<DnsRecord>, DnsError>;

    /// Creates a DNS record in a zone (idempotent).
    ///
    /// If a record with the same type and name already exists with the same content,
    /// it returns the existing record (idempotent success).
    ///
    /// If a record exists with different content, it returns `RecordAlreadyExists` error.
    ///
    /// # Arguments
    /// * `credentials` - Provider-specific credentials
    /// * `zone` - The DNS zone to create the record in
    /// * `request` - The record creation request
    ///
    /// # Returns
    /// The created or existing DNS record.
    async fn create_record(
        &self,
        credentials: &Credentials,
        zone: &DnsZone,
        request: CreateRecordRequest,
    ) -> Result<DnsRecord, DnsError>;

    /// Deletes a DNS record by ID.
    ///
    /// # Arguments
    /// * `credentials` - Provider-specific credentials
    /// * `zone` - The DNS zone containing the record
    /// * `record_id` - The provider-specific record ID
    ///
    /// # Safety
    /// This method will refuse to delete protected record types (NS, SOA).
    async fn delete_record(
        &self,
        credentials: &Credentials,
        zone: &DnsZone,
        record_id: &str,
    ) -> Result<(), DnsError>;
}

/// Credentials for authenticating with DNS providers.
///
/// Different providers use different authentication methods:
/// - Bearer token (DigitalOcean, Hetzner, Linode, Vultr)
/// - Email + Global API Key (Cloudflare)
/// - API Key (Bunny)
#[derive(Debug, Clone)]
pub enum Credentials {
    /// Bearer token authentication (most providers).
    BearerToken(String),

    /// Cloudflare-specific authentication with email and global API key.
    CloudflareApiKey { email: String, api_key: String },

    /// Simple API key authentication (Bunny).
    ApiKey(String),
}

impl Credentials {
    /// Creates bearer token credentials.
    pub fn bearer(token: impl Into<String>) -> Self {
        Self::BearerToken(token.into())
    }

    /// Creates Cloudflare credentials.
    pub fn cloudflare(email: impl Into<String>, api_key: impl Into<String>) -> Self {
        Self::CloudflareApiKey {
            email: email.into(),
            api_key: api_key.into(),
        }
    }

    /// Creates API key credentials.
    pub fn api_key(key: impl Into<String>) -> Self {
        Self::ApiKey(key.into())
    }
}
