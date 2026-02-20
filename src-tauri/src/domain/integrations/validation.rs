//! Central credential validation dispatcher.

use super::credentials::IntegrationCredentials;
use super::model::IntegrationType;
use super::providers::{bearer, bunny, cloudflare, scaleway};
use crate::error::Result;

/// Validates credentials against the provider's API.
/// Returns potentially updated credentials (e.g. Cloudflare R2 token added).
pub async fn validate_credentials(
    provider: IntegrationType,
    credentials: IntegrationCredentials,
    is_edit: bool,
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
        IntegrationType::Cloudflare => cloudflare::validate(&credentials, is_edit).await,
        IntegrationType::Scaleway => {
            scaleway::validate(&credentials).await?;
            Ok(credentials)
        }
    }
}
