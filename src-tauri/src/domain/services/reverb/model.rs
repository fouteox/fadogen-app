//! Reverb domain models.

use crate::domain::services::singleton::{
    ServiceMetadata, ServiceStatusResponse, StandardSingletonConfig,
};

/// Default Reverb WebSocket port.
pub const REVERB_DEFAULT_PORT: u16 = 8080;

/// The single application the shared Reverb server serves. Its `config/reverb.php`
/// holds the `config` provider with this one entry, read from the `.env` the
/// published archive carries, and accepts any origin. A client announcing a key
/// the server does not know is refused, so a generated project writes these
/// three verbatim rather than credentials of its own.
///
/// They live here because the archive is the authority and nothing in this
/// repository starts Reverb with them, unlike the Typesense API key the manager
/// passes on the command line. `reverb_env_matches_the_published_application`
/// holds the two sides together.
pub const REVERB_APP_ID: &str = "1001";
pub const REVERB_APP_KEY: &str = "laravel-fadogen";
pub const REVERB_APP_SECRET: &str = "secret";

/// The subdomain the Proxy local mounts Reverb on. A generated project
/// addresses the same name, through
/// [`crate::domain::services::caddy::shared_service_host`], so the block and
/// the `.env` cannot name different hosts.
pub const REVERB_PROXY_SUBDOMAIN: &str = "reverb";

pub type ReverbConfig = StandardSingletonConfig;
pub type ReverbStatusResponse = ServiceStatusResponse<ReverbConfig>;

/// Wrapper for server response.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct ReverbMetadataResponse {
    pub reverb: ServiceMetadata,
}
