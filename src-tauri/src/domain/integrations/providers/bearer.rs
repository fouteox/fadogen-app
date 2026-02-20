//! Bearer token validation for VPS providers and Hetzner DNS.

use super::{http_client, send_validated};
use crate::domain::integrations::credentials::IntegrationCredentials;
use crate::domain::integrations::model::IntegrationType;
use crate::error::{AppError, Result};

async fn validate_with_bearer(url: &str, token: &str, provider: &str) -> Result<()> {
    let client = http_client()?;
    send_validated(
        client.get(url).bearer_auth(token),
        &format!("{provider} credential validation"),
    )
    .await?;
    Ok(())
}

pub async fn validate_vps(provider: IntegrationType, creds: &IntegrationCredentials) -> Result<()> {
    let token = creds.as_bearer_token()?;

    let url = match provider {
        IntegrationType::DigitalOcean => "https://api.digitalocean.com/v2/regions",
        IntegrationType::Hetzner => "https://api.hetzner.cloud/v1/locations",
        IntegrationType::Vultr => "https://api.vultr.com/v2/regions",
        IntegrationType::Linode => "https://api.linode.com/v4/regions",
        _ => {
            return Err(AppError::IntegrationValidation(format!(
                "{} is not a VPS provider",
                provider.display_name()
            )));
        }
    };

    validate_with_bearer(url, token, provider.display_name()).await
}

pub async fn validate_hetzner_dns(creds: &IntegrationCredentials) -> Result<()> {
    let token = creds.as_bearer_token()?;

    let client = http_client()?;
    send_validated(
        client
            .get("https://dns.hetzner.com/api/v1/zones")
            .header("Auth-API-Token", token),
        "Hetzner DNS credential validation",
    )
    .await?;
    Ok(())
}
