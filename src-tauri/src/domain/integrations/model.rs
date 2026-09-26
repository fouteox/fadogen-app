//! Integration domain models.

use std::str::FromStr;

use serde::{Deserialize, Serialize};

use super::error::IntegrationError;

/// Functional capabilities provided by a cloud integration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum IntegrationCapability {
    Dns,
    VpsProvider,
    Tunnel,
    Backup,
}

/// Authentication method required by a provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum AuthMethod {
    BearerToken,
    ApiKey,
    AccessKeyAndSecret,
}

/// Strategy for handling linked servers when deleting an integration.
#[derive(Debug, Clone, Copy, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ServerStrategy {
    /// No linked servers, just delete the integration.
    None,
    /// Delete linked servers (and best-effort remove from cloud provider).
    Delete,
    /// Detach linked servers (set integration_id to None, provider to "custom").
    Detach,
}

/// Types of cloud integrations supported.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type, sqlx::Type,
)]
#[serde(rename_all = "snake_case")]
#[sqlx(rename_all = "snake_case")]
pub enum IntegrationType {
    /// Cloudflare - DNS, Tunnel, R2 backup.
    Cloudflare,
    /// DigitalOcean - DNS, VPS.
    DigitalOcean,
    /// Hetzner Cloud - VPS only (DNS is separate).
    Hetzner,
    /// Hetzner DNS - DNS only.
    HetznerDns,
    /// Vultr - DNS, VPS.
    Vultr,
    /// Linode - DNS, VPS.
    Linode,
    /// Bunny - DNS only.
    Bunny,
    /// Scaleway - Backup storage.
    Scaleway,
}

impl IntegrationType {
    pub const ALL: &'static [Self] = &[
        Self::Cloudflare,
        Self::DigitalOcean,
        Self::Hetzner,
        Self::HetznerDns,
        Self::Vultr,
        Self::Linode,
        Self::Bunny,
        Self::Scaleway,
    ];

    pub const CLOUDFLARE_API_BASE: &str = "https://api.cloudflare.com/client/v4";
    pub const DIGITALOCEAN_API_BASE: &str = "https://api.digitalocean.com/v2";
    pub const HETZNER_API_BASE: &str = "https://api.hetzner.cloud/v1";
    pub const HETZNER_DNS_API_BASE: &str = "https://dns.hetzner.com/api/v1";
    pub const VULTR_API_BASE: &str = "https://api.vultr.com/v2";
    pub const LINODE_API_BASE: &str = "https://api.linode.com/v4";
    pub const BUNNY_API_BASE: &str = "https://api.bunny.net";

    /// Returns the base API URL for this provider, if applicable.
    pub fn api_base_url(&self) -> Option<&'static str> {
        match self {
            Self::Cloudflare => Some(Self::CLOUDFLARE_API_BASE),
            Self::DigitalOcean => Some(Self::DIGITALOCEAN_API_BASE),
            Self::Hetzner => Some(Self::HETZNER_API_BASE),
            Self::HetznerDns => Some(Self::HETZNER_DNS_API_BASE),
            Self::Vultr => Some(Self::VULTR_API_BASE),
            Self::Linode => Some(Self::LINODE_API_BASE),
            Self::Bunny => Some(Self::BUNNY_API_BASE),
            Self::Scaleway => None,
        }
    }

    /// Returns the API path used to validate credentials for VPS providers.
    pub fn validation_path(&self) -> Option<&'static str> {
        match self {
            Self::DigitalOcean => Some("/regions"),
            Self::Hetzner => Some("/locations"),
            Self::Vultr => Some("/regions"),
            Self::Linode => Some("/regions"),
            _ => None,
        }
    }

    /// Returns the functional capabilities provided by this integration. The
    /// DNS capability is derived from the lego mapping: hosting authoritative
    /// DNS and having a lego DNS-01 provider code are the same fact.
    pub fn capabilities(&self) -> Vec<IntegrationCapability> {
        let mut capabilities = Vec::new();
        if self.lego_dns_provider().is_some() {
            capabilities.push(IntegrationCapability::Dns);
        }
        match self {
            Self::Cloudflare => {
                capabilities.push(IntegrationCapability::Tunnel);
                capabilities.push(IntegrationCapability::Backup);
            }
            Self::DigitalOcean | Self::Hetzner | Self::Vultr | Self::Linode => {
                capabilities.push(IntegrationCapability::VpsProvider);
            }
            Self::Scaleway => capabilities.push(IntegrationCapability::Backup),
            Self::HetznerDns | Self::Bunny => {}
        }
        capabilities
    }

    /// Returns the lego DNS provider code for this integration's authoritative
    /// DNS, for the ACME DNS-01 challenge, or `None` if it doesn't host DNS.
    /// lego reads the API token from the environment variable matching the
    /// code. Consumed by the future site deployment flow; already the source
    /// of the DNS capability above.
    pub fn lego_dns_provider(&self) -> Option<&'static str> {
        match self {
            Self::Cloudflare => Some("cloudflare"),
            Self::DigitalOcean => Some("digitalocean"),
            Self::HetznerDns => Some("hetzner"),
            Self::Vultr => Some("vultr"),
            Self::Linode => Some("linode"),
            Self::Bunny => Some("bunny"),
            Self::Hetzner | Self::Scaleway => None,
        }
    }

    /// Returns the human-readable display name.
    pub fn display_name(&self) -> &'static str {
        match self {
            Self::Cloudflare => "Cloudflare",
            Self::DigitalOcean => "DigitalOcean",
            Self::Hetzner => "Hetzner Cloud",
            Self::HetznerDns => "Hetzner DNS",
            Self::Vultr => "Vultr",
            Self::Linode => "Linode",
            Self::Bunny => "Bunny",
            Self::Scaleway => "Scaleway",
        }
    }

    /// Returns the authentication method required by this provider.
    pub fn auth_method(&self) -> AuthMethod {
        match self {
            Self::Cloudflare
            | Self::DigitalOcean
            | Self::Hetzner
            | Self::HetznerDns
            | Self::Vultr
            | Self::Linode => AuthMethod::BearerToken,
            Self::Bunny => AuthMethod::ApiKey,
            Self::Scaleway => AuthMethod::AccessKeyAndSecret,
        }
    }

    /// Returns static metadata describing this provider for the UI.
    pub fn into_provider_info(self) -> ProviderInfo {
        ProviderInfo {
            integration_type: self,
            display_name: self.display_name().to_owned(),
            auth_method: self.auth_method(),
            capabilities: self.capabilities(),
        }
    }
}

/// Static metadata describing a cloud provider for the UI.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ProviderInfo {
    #[serde(rename = "type")]
    pub integration_type: IntegrationType,
    pub display_name: String,
    pub auth_method: AuthMethod,
    pub capabilities: Vec<IntegrationCapability>,
}

impl FromStr for IntegrationType {
    type Err = IntegrationError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "cloudflare" => Ok(Self::Cloudflare),
            "digital_ocean" => Ok(Self::DigitalOcean),
            "hetzner" => Ok(Self::Hetzner),
            "hetzner_dns" => Ok(Self::HetznerDns),
            "vultr" => Ok(Self::Vultr),
            "linode" => Ok(Self::Linode),
            "bunny" => Ok(Self::Bunny),
            "scaleway" => Ok(Self::Scaleway),
            _ => Err(IntegrationError::InvalidInput(format!(
                "Unknown integration type: {s}"
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use IntegrationCapability::{Backup, Dns, Tunnel, VpsProvider};

    /// The capabilities each integration declares, pinned: the DNS
    /// capability is the authority of the credential over zones that the
    /// incident recovery of ADR 0023 reads, so its list must not drift.
    fn expected_capabilities(integration: IntegrationType) -> Vec<IntegrationCapability> {
        match integration {
            IntegrationType::Cloudflare => vec![Dns, Tunnel, Backup],
            IntegrationType::DigitalOcean => vec![Dns, VpsProvider],
            IntegrationType::Hetzner => vec![VpsProvider],
            IntegrationType::HetznerDns => vec![Dns],
            IntegrationType::Vultr => vec![Dns, VpsProvider],
            IntegrationType::Linode => vec![Dns, VpsProvider],
            IntegrationType::Bunny => vec![Dns],
            IntegrationType::Scaleway => vec![Backup],
        }
    }

    #[test]
    fn every_integration_declares_its_pinned_capabilities() {
        for integration in IntegrationType::ALL {
            assert_eq!(
                integration.capabilities(),
                expected_capabilities(*integration),
                "{integration:?}"
            );
        }
    }
}
