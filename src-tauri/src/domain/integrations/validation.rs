//! Central credential validation dispatcher.

use super::credentials::IntegrationCredentials;
use super::error::Result;
use super::model::IntegrationType;
use super::providers::{bearer, bunny, cloudflare, scaleway};

/// Validates credentials against the provider's API.
/// Returns the (unchanged) credentials on success.
pub async fn validate_credentials(
    provider: IntegrationType,
    credentials: IntegrationCredentials,
) -> Result<IntegrationCredentials> {
    match provider {
        IntegrationType::DigitalOcean
        | IntegrationType::Hetzner
        | IntegrationType::Vultr
        | IntegrationType::Linode => {
            bearer::validate_vps(provider, &credentials).await?;
            Ok(credentials)
        }
        IntegrationType::HetznerDns => {
            bearer::validate_hetzner_dns(&credentials).await?;
            Ok(credentials)
        }
        IntegrationType::Bunny => {
            bunny::validate(&credentials).await?;
            Ok(credentials)
        }
        IntegrationType::Cloudflare => cloudflare::validate(&credentials).await,
        IntegrationType::Scaleway => {
            scaleway::validate(&credentials).await?;
            Ok(credentials)
        }
    }
}
