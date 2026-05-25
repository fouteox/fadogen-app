//! Cloud provider implementations for server management.

pub mod digitalocean;
pub mod hetzner;
pub mod linode;
pub mod vultr;

use crate::domain::integrations::credentials::IntegrationCredentials;
use crate::domain::integrations::error::{IntegrationError, Result};
use crate::domain::integrations::model::IntegrationType;
use crate::domain::servers::model::{
    CreateServerParams, ProviderServerInfo, ServerRegion, ServerSize, SshKeyRef,
};
use crate::domain::teams::envelope::TeamPayload;
use crate::infra::http::{api_client, send_validated};
use serde::de::DeserializeOwned;

// ---------------------------------------------------------------------------
// Shared HTTP helpers for all providers
// ---------------------------------------------------------------------------

pub(super) async fn api_get<T: DeserializeOwned>(
    token: &str,
    url: String,
    context: &str,
) -> Result<T> {
    let client = api_client().map_err(|e| IntegrationError::CloudProvider(e.to_string()))?;
    send_validated(client.get(url).bearer_auth(token), context)
        .await
        .map_err(|e| IntegrationError::CloudProvider(e.to_string()))?
        .json()
        .await
        .map_err(|e| IntegrationError::CloudProvider(format!("{context} parse: {e}")))
}

pub(super) async fn api_post<T: DeserializeOwned>(
    token: &str,
    url: String,
    body: &serde_json::Value,
    context: &str,
) -> Result<T> {
    let client = api_client().map_err(|e| IntegrationError::CloudProvider(e.to_string()))?;
    send_validated(client.post(url).bearer_auth(token).json(body), context)
        .await
        .map_err(|e| IntegrationError::CloudProvider(e.to_string()))?
        .json()
        .await
        .map_err(|e| IntegrationError::CloudProvider(format!("{context} parse: {e}")))
}

pub(super) async fn api_delete(token: &str, url: String, context: &str) -> Result<()> {
    let client = api_client().map_err(|e| IntegrationError::CloudProvider(e.to_string()))?;
    send_validated(client.delete(url).bearer_auth(token), context)
        .await
        .map_err(|e| IntegrationError::CloudProvider(e.to_string()))?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Pagination
// ---------------------------------------------------------------------------

/// One page of a provider's paginated list endpoint.
///
/// Providers expose the "next page" differently — DigitalOcean returns its full
/// URL, Hetzner and Linode a page number, Vultr a cursor — so each response type
/// builds the next URL itself from the endpoint `base` and the initial `query`
/// (which carries any filters plus a large `per_page`).
pub(super) trait ListPage<T> {
    /// Consumes the page into its items.
    fn into_items(self) -> Vec<T>;
    /// URL of the next page, or `None` when this is the last page.
    fn next_url(&self, base: &str, query: &str) -> Option<String>;
}

/// Fetches every page of a list endpoint, following the provider's pagination.
///
/// `base` is the endpoint URL without query; `query` is the initial query
/// string (starting with `?`, including a large `per_page` so a single request
/// usually suffices). Following further pages is a safety net for lists that
/// ever exceed one page.
pub(super) async fn fetch_all<T, P>(
    token: &str,
    base: &str,
    query: &str,
    context: &str,
) -> Result<Vec<T>>
where
    P: ListPage<T> + DeserializeOwned,
{
    let mut next = Some(format!("{base}{query}"));
    let mut items = Vec::new();
    while let Some(url) = next.take() {
        let page: P = api_get(token, url, context).await?;
        next = page.next_url(base, query);
        items.extend(page.into_items());
    }
    Ok(items)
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

    pub async fn get_latest_debian_image(&self, token: &str, size_slug: &str) -> Result<String> {
        forward_to_provider!(self, get_latest_debian_image(token, size_slug))
    }

    /// Registers (or inlines) an SSH public key for use at server creation.
    pub async fn register_ssh_key(
        &self,
        token: &str,
        name: &str,
        public_key: &str,
    ) -> Result<SshKeyRef> {
        forward_to_provider!(self, register_ssh_key(token, name, public_key))
    }

    pub async fn create_server(&self, params: CreateServerParams) -> Result<ProviderServerInfo> {
        forward_to_provider!(self, create_server(params))
    }

    /// Fetches the public IPv4 of a server, if the provider has assigned one yet.
    pub async fn get_server_ip(&self, token: &str, provider_id: &str) -> Result<Option<String>> {
        forward_to_provider!(self, get_server_ip(token, provider_id))
    }

    pub async fn delete_server(&self, token: &str, provider_id: &str) -> Result<()> {
        forward_to_provider!(self, delete_server(token, provider_id))
    }

    /// Deletes a previously registered SSH key (teardown of [`SshKeyRef`]).
    pub async fn delete_ssh_key(&self, token: &str, key_id: &str) -> Result<()> {
        forward_to_provider!(self, delete_ssh_key(token, key_id))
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
        other => Err(IntegrationError::CloudProvider(format!(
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
            IntegrationError::Validation(format!("Integration {} not found", integration_id))
        })?;

    let int_type = integration.provider;

    let creds: IntegrationCredentials = serde_json::from_str(&integration.credentials)
        .map_err(|e| IntegrationError::Validation(format!("Failed to parse credentials: {e}")))?;
    let token = creds.as_bearer_token()?.to_string();
    let provider = create_provider(int_type)?;

    Ok((provider, token, int_type))
}
