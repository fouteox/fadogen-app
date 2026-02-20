//! Integration domain models.

use serde::{Deserialize, Serialize};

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
