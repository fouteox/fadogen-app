//! Cloud provider implementations for server management.

pub mod digitalocean;
pub mod hetzner;
pub mod linode;
pub mod vultr;

use crate::domain::integrations::credentials::IntegrationCredentials;
use crate::domain::integrations::model::IntegrationType;
use crate::domain::servers::model::{
    CreateServerParams, ProviderServerInfo, ServerRegion, ServerSize,
};
use crate::domain::teams::envelope::TeamPayload;
use crate::error::{AppError, Result};
use crate::infrastructure::http::{api_client, send_validated};
use serde::de::DeserializeOwned;

// ---------------------------------------------------------------------------
// Shared HTTP helpers for all providers
// ---------------------------------------------------------------------------

pub(super) async fn api_get<T: DeserializeOwned>(
    token: &str,
    url: String,
    context: &str,
) -> Result<T> {
    let client = api_client()?;
    send_validated(client.get(url).bearer_auth(token), context)
        .await?
        .json()
        .await
        .map_err(|e| AppError::CloudProviderError(format!("{context} parse: {e}")))
}

pub(super) async fn api_post<T: DeserializeOwned>(
    token: &str,
    url: String,
    body: &serde_json::Value,
    context: &str,
) -> Result<T> {
    let client = api_client()?;
    send_validated(client.post(url).bearer_auth(token).json(body), context)
        .await?
        .json()
        .await
        .map_err(|e| AppError::CloudProviderError(format!("{context} parse: {e}")))
}

pub(super) async fn api_delete(token: &str, url: String, context: &str) -> Result<()> {
    let client = api_client()?;
    send_validated(client.delete(url).bearer_auth(token), context).await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Enum dispatch
// ---------------------------------------------------------------------------

macro_rules! forward_to_provider {
    ($self:expr, $method:ident ( $($arg:expr),* )) => {
        match $self {
            Self::DigitalOcean(p) => p.$method($($arg),*).await,
            Self::Hetzner(p) => p.$method($($arg),*).await,
            Self::Vultr(p) => p.$method($($arg),*).await,
            Self::Linode(p) => p.$method($($arg),*).await,
        }
    };
}

/// Enum dispatch for cloud providers (no dyn trait — async methods).
pub enum CloudProviderImpl {
    DigitalOcean(digitalocean::DigitalOceanProvider),
    Hetzner(hetzner::HetznerProvider),
    Vultr(vultr::VultrProvider),
    Linode(linode::LinodeProvider),
}

impl CloudProviderImpl {
    pub async fn list_regions(&self, token: &str) -> Result<Vec<ServerRegion>> {
        forward_to_provider!(self, list_regions(token))
    }

    pub async fn list_sizes(&self, token: &str) -> Result<Vec<ServerSize>> {
        forward_to_provider!(self, list_sizes(token))
    }

    pub async fn get_latest_debian_image(&self, token: &str) -> Result<String> {
        forward_to_provider!(self, get_latest_debian_image(token))
    }

    pub async fn create_server(&self, params: CreateServerParams) -> Result<ProviderServerInfo> {
        forward_to_provider!(self, create_server(params))
    }

    pub async fn delete_server(&self, token: &str, provider_id: &str) -> Result<()> {
        forward_to_provider!(self, delete_server(token, provider_id))
    }
}

/// Factory: create the right provider implementation from an integration type.
pub fn create_provider(integration_type: IntegrationType) -> Result<CloudProviderImpl> {
    match integration_type {
        IntegrationType::DigitalOcean => Ok(CloudProviderImpl::DigitalOcean(
            digitalocean::DigitalOceanProvider,
        )),
        IntegrationType::Hetzner => Ok(CloudProviderImpl::Hetzner(hetzner::HetznerProvider)),
        IntegrationType::Vultr => Ok(CloudProviderImpl::Vultr(vultr::VultrProvider)),
        IntegrationType::Linode => Ok(CloudProviderImpl::Linode(linode::LinodeProvider)),
        other => Err(AppError::CloudProviderError(format!(
            "{} is not a VPS provider",
            other.display_name()
        ))),
    }
}

/// Resolves a cloud provider implementation + bearer token from an integration
/// stored in a decrypted team payload.
pub fn resolve_from_payload(
    payload: &TeamPayload,
    integration_id: &str,
) -> Result<(CloudProviderImpl, String, IntegrationType)> {
    let integration = payload
        .integrations
        .iter()
        .find(|i| i.id == integration_id)
        .ok_or_else(|| {
            AppError::IntegrationValidation(format!("Integration {} not found", integration_id))
        })?;

    let int_type: IntegrationType = integration.provider.parse()?;

    let creds: IntegrationCredentials =
        serde_json::from_str(&integration.credentials).map_err(|e| {
            AppError::IntegrationValidation(format!("Failed to parse credentials: {e}"))
        })?;
    let token = creds.as_bearer_token()?.to_string();
    let provider = create_provider(int_type)?;

    Ok((provider, token, int_type))
}
