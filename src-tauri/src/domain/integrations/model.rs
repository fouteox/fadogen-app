//! Integration domain models.

use std::str::FromStr;

use serde::{Deserialize, Serialize};

use super::error::IntegrationError;

/// Strategy for handling linked servers when deleting an integration.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServerStrategy {
    /// No linked servers — just delete the integration.
    None,
    /// Delete linked servers (and best-effort remove from cloud provider).
    Delete,
    /// Detach linked servers (set integration_id to None, provider to "custom").
    Detach,
}

/// Types of cloud integrations supported.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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

    /// Returns the serde snake_case key for this provider.
    pub fn as_key(&self) -> &'static str {
        match self {
            Self::Cloudflare => "cloudflare",
            Self::DigitalOcean => "digital_ocean",
            Self::Hetzner => "hetzner",
            Self::HetznerDns => "hetzner_dns",
            Self::Vultr => "vultr",
            Self::Linode => "linode",
            Self::Bunny => "bunny",
            Self::Scaleway => "scaleway",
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
