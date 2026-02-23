//! Bearer token validation for VPS providers and Hetzner DNS.

use super::{api_client, send_validated};
use crate::domain::integrations::credentials::IntegrationCredentials;
use crate::domain::integrations::error::{IntegrationError, Result};
use crate::domain::integrations::model::IntegrationType;

async fn validate_with_bearer(url: &str, token: &str, provider: &str) -> Result<()> {
    let client = api_client().map_err(|e| IntegrationError::Validation(e.to_string()))?;
    send_validated(
        client.get(url).bearer_auth(token),
        &format!("{provider} credential validation"),
    )
    .await
    .map_err(|e| IntegrationError::Validation(e.to_string()))?;
    Ok(())
}

pub async fn validate_vps(provider: IntegrationType, creds: &IntegrationCredentials) -> Result<()> {
    let token = creds.as_bearer_token()?;
    let name = provider.display_name();

    let base = provider
        .api_base_url()
        .ok_or_else(|| IntegrationError::Validation(format!("{name} is not a VPS provider")))?;
    let path = provider.validation_path().ok_or_else(|| {
        IntegrationError::Validation(format!("{name} has no validation endpoint"))
    })?;

    validate_with_bearer(&format!("{base}{path}"), token, name).await
}

pub async fn validate_hetzner_dns(creds: &IntegrationCredentials) -> Result<()> {
    let token = creds.as_bearer_token()?;

    let client = api_client().map_err(|e| IntegrationError::Validation(e.to_string()))?;
    send_validated(
        client
            .get(format!("{}/zones", IntegrationType::HETZNER_DNS_API_BASE))
            .header("Auth-API-Token", token),
        "Hetzner DNS credential validation",
    )
    .await
    .map_err(|e| IntegrationError::Validation(e.to_string()))?;
    Ok(())
}
