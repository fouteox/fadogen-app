//! Cloud provider implementations for server management.

pub mod digitalocean;
pub mod hetzner;
pub mod linode;
pub mod vultr;

use crate::domain::integrations::credentials::IntegrationCredentials;
use crate::domain::integrations::model::IntegrationType;
use crate::domain::servers::error::{Result, ServerError};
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
    let client = api_client().map_err(|e| ServerError::CloudProvider(e.to_string()))?;
    send_validated(client.get(url).bearer_auth(token), context)
        .await
        .map_err(|e| ServerError::CloudProvider(e.to_string()))?
        .json()
        .await
        .map_err(|e| ServerError::CloudProvider(format!("{context} parse: {e}")))
}

pub(super) async fn api_post<T: DeserializeOwned>(
    token: &str,
    url: String,
    body: &serde_json::Value,
    context: &str,
) -> Result<T> {
    let client = api_client().map_err(|e| ServerError::CloudProvider(e.to_string()))?;
    send_validated(client.post(url).bearer_auth(token).json(body), context)
        .await
        .map_err(|e| ServerError::CloudProvider(e.to_string()))?
        .json()
        .await
        .map_err(|e| ServerError::CloudProvider(format!("{context} parse: {e}")))
}

pub(super) async fn api_delete(token: &str, url: String, context: &str) -> Result<()> {
    let client = api_client().map_err(|e| ServerError::CloudProvider(e.to_string()))?;
    send_validated(client.delete(url).bearer_auth(token), context)
        .await
        .map_err(|e| ServerError::CloudProvider(e.to_string()))?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Pagination
// ---------------------------------------------------------------------------

/// One page of a provider's paginated list endpoint.
///
/// Providers expose the "next page" differently, DigitalOcean returns its full
/// URL, Hetzner and Linode a page number, Vultr a cursor, so each response type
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
// Debian image selection
// ---------------------------------------------------------------------------

/// Minimum Debian major version accepted on provisioned servers (ADR 0004:
/// the first release whose packages satisfy the Podman >= 5.4 floor).
pub(super) const MIN_DEBIAN_MAJOR: u32 = 13;

/// Extracts the Debian major version from a provider's image identifier: the
/// first integer following a case-insensitive `debian` (e.g. `debian-13-x64`,
/// `linode/debian13`, `Debian 13 x64 (trixie)`).
pub(super) fn debian_major(text: &str) -> Option<u32> {
    let lower = text.to_ascii_lowercase();
    let after = &lower[lower.find("debian")? + "debian".len()..];
    let digits: String = after
        .chars()
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse().ok()
}

/// Picks the value paired with the newest Debian major `>= MIN_DEBIAN_MAJOR`,
/// whatever order the API returned the candidates in. On equal majors the
/// earliest candidate wins, so a provider listing newest-first (Hetzner)
/// keeps its newest image. `None` when no candidate qualifies.
pub(super) fn pick_newest_debian<T>(candidates: impl IntoIterator<Item = (u32, T)>) -> Option<T> {
    candidates
        .into_iter()
        .filter(|(major, _)| *major >= MIN_DEBIAN_MAJOR)
        .fold(None, |best: Option<(u32, T)>, candidate| match best {
            Some((best_major, _)) if best_major >= candidate.0 => best,
            _ => Some(candidate),
        })
        .map(|(_, value)| value)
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

/// Enum dispatch for cloud providers (no dyn trait, async methods).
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

    /// Fetches the public IPv4 of a server, if the provider has assigned one yet.
    pub async fn get_server_ip(&self, token: &str, provider_id: &str) -> Result<Option<String>> {
        forward_to_provider!(self, get_server_ip(token, provider_id))
    }

    pub async fn delete_server(&self, token: &str, provider_id: &str) -> Result<()> {
        forward_to_provider!(self, delete_server(token, provider_id))
    }
}

/// Provider operations that participate in the lifetime of a bootstrap key.
pub(crate) trait ServerCreator {
    async fn get_latest_debian_image(&self, token: &str, size_slug: &str) -> Result<String>;

    /// Registers (or inlines) an SSH public key for use at server creation.
    async fn register_ssh_key(
        &self,
        token: &str,
        name: &str,
        public_key: &str,
    ) -> Result<SshKeyRef>;

    async fn create_server(&self, params: CreateServerParams) -> Result<ProviderServerInfo>;

    /// Deletes a previously registered SSH key (teardown of [`SshKeyRef`]).
    async fn delete_ssh_key(&self, token: &str, key_id: &str) -> Result<()>;
}

impl ServerCreator for CloudProviderImpl {
    async fn get_latest_debian_image(&self, token: &str, size_slug: &str) -> Result<String> {
        forward_to_provider!(self, get_latest_debian_image(token, size_slug))
    }

    /// Registers (or inlines) an SSH public key for use at server creation.
    async fn register_ssh_key(
        &self,
        token: &str,
        name: &str,
        public_key: &str,
    ) -> Result<SshKeyRef> {
        forward_to_provider!(self, register_ssh_key(token, name, public_key))
    }

    async fn create_server(&self, params: CreateServerParams) -> Result<ProviderServerInfo> {
        forward_to_provider!(self, create_server(params))
    }

    /// Deletes a previously registered SSH key (teardown of [`SshKeyRef`]).
    async fn delete_ssh_key(&self, token: &str, key_id: &str) -> Result<()> {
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
        other => Err(ServerError::CloudProvider(format!(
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
            ServerError::Validation(format!("Integration {} not found", integration_id))
        })?;

    let int_type = integration.provider;

    let creds: IntegrationCredentials = serde_json::from_str(&integration.credentials)
        .map_err(|e| ServerError::Validation(format!("Failed to parse credentials: {e}")))?;
    let token = creds.as_bearer_token()?.to_string();
    let provider = create_provider(int_type)?;

    Ok((provider, token, int_type))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debian_major_parses_every_provider_identifier_shape() {
        assert_eq!(debian_major("debian-13-x64"), Some(13)); // DigitalOcean
        assert_eq!(debian_major("debian-13"), Some(13)); // Hetzner
        assert_eq!(debian_major("linode/debian13"), Some(13)); // Linode
        assert_eq!(debian_major("Debian 13 x64 (trixie)"), Some(13)); // Vultr

        assert_eq!(debian_major("ubuntu-24-04-x64"), None);
        assert_eq!(debian_major("debian"), None);
    }

    #[test]
    fn pick_newest_debian_ignores_list_order_and_the_floor_below_13() {
        // Shuffled order with Debian 12 and 13 present: 13 wins, never "the
        // last element the API happened to return".
        let picked = pick_newest_debian(vec![(13, "debian-13"), (12, "debian-12")]);
        assert_eq!(picked, Some("debian-13"));
        let picked = pick_newest_debian(vec![(12, "debian-12"), (13, "debian-13")]);
        assert_eq!(picked, Some("debian-13"));

        // A newer major beats 13.
        let picked = pick_newest_debian(vec![(13, "debian-13"), (14, "debian-14")]);
        assert_eq!(picked, Some("debian-14"));

        // Nothing at or above the floor: no image, never a silent Debian 12.
        assert_eq!(pick_newest_debian(vec![(12, "debian-12")]), None);
        assert_eq!(pick_newest_debian(Vec::<(u32, &str)>::new()), None);
    }

    #[test]
    fn pick_newest_debian_keeps_the_earliest_candidate_on_equal_majors() {
        // Hetzner lists newest-first (sort=created:desc): with several images
        // of the same major, the first, the most recent, must win.
        let picked = pick_newest_debian(vec![(13, "debian-13-new"), (13, "debian-13-old")]);
        assert_eq!(picked, Some("debian-13-new"));
    }
}
