//! Integration domain models.
//!
//! These models are scaffolding for future phases (DNS, VPS providers).

#![allow(dead_code)]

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
    /// GitHub - CI/CD.
    GitHub,
    /// Scaleway - Backup storage.
    Scaleway,
    /// Dropbox - Backup storage.
    Dropbox,
}

impl IntegrationType {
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
            Self::GitHub => "GitHub",
            Self::Scaleway => "Scaleway",
            Self::Dropbox => "Dropbox",
        }
    }

    /// Returns the capabilities of this integration type.
    pub fn capabilities(&self) -> Vec<IntegrationCapability> {
        match self {
            Self::Cloudflare => vec![
                IntegrationCapability::Dns,
                IntegrationCapability::Tunnel,
                IntegrationCapability::Backup,
            ],
            Self::DigitalOcean => vec![
                IntegrationCapability::Dns,
                IntegrationCapability::VpsProvider,
            ],
            Self::Hetzner => vec![IntegrationCapability::VpsProvider],
            Self::HetznerDns => vec![IntegrationCapability::Dns],
            Self::Vultr | Self::Linode => vec![
                IntegrationCapability::Dns,
                IntegrationCapability::VpsProvider,
            ],
            Self::Bunny => vec![IntegrationCapability::Dns],
            Self::GitHub => vec![IntegrationCapability::Cicd],
            Self::Scaleway | Self::Dropbox => vec![IntegrationCapability::Backup],
        }
    }

    /// Returns true if this integration supports the given capability.
    pub fn supports(&self, capability: IntegrationCapability) -> bool {
        self.capabilities().contains(&capability)
    }

    /// Returns the authentication method used by this integration.
    pub fn auth_method(&self) -> AuthMethod {
        match self {
            Self::Cloudflare => AuthMethod::EmailAndApiKey,
            Self::Dropbox => AuthMethod::OAuth2,
            Self::Scaleway => AuthMethod::AccessKeyAndSecret,
            Self::Bunny => AuthMethod::ApiKey,
            _ => AuthMethod::BearerToken,
        }
    }
}

/// Capabilities that an integration can provide.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntegrationCapability {
    /// DNS zone and record management.
    Dns,
    /// VPS server provisioning.
    VpsProvider,
    /// Secure tunnel access (Cloudflare Tunnels).
    Tunnel,
    /// CI/CD (GitHub Actions).
    Cicd,
    /// Backup storage (S3-compatible, Dropbox).
    Backup,
}

impl IntegrationCapability {
    /// Returns the human-readable display name.
    pub fn display_name(&self) -> &'static str {
        match self {
            Self::Dns => "DNS",
            Self::VpsProvider => "VPS Provider",
            Self::Tunnel => "Tunnel",
            Self::Cicd => "CI/CD",
            Self::Backup => "Backup",
        }
    }
}

/// Authentication methods used by different providers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthMethod {
    /// Bearer token (most providers).
    BearerToken,
    /// Email + Global API Key (Cloudflare).
    EmailAndApiKey,
    /// Simple API key (Bunny).
    ApiKey,
    /// Access Key + Secret Key (Scaleway).
    AccessKeyAndSecret,
    /// OAuth2 with refresh token (Dropbox).
    OAuth2,
}

/// A configured cloud integration.
///
/// Note: Credentials are stored in the OS keychain, not in this struct.
/// This struct only contains metadata stored in SQLite.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Integration {
    /// Unique ID.
    pub id: String,
    /// Integration type.
    pub integration_type: IntegrationType,
    /// Whether credentials are configured (stored in keychain).
    pub is_configured: bool,
    /// When the integration was created.
    pub created_at: String,
    /// When the integration was last updated.
    pub updated_at: String,
}

impl Integration {
    /// Returns true if this integration supports the given capability.
    pub fn supports(&self, capability: IntegrationCapability) -> bool {
        self.integration_type.supports(capability)
    }

    /// Returns the display name for this integration.
    pub fn display_name(&self) -> &'static str {
        self.integration_type.display_name()
    }
}
