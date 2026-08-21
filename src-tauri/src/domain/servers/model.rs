//! Server provider models for cloud API interactions.

use serde::{Deserialize, Serialize};

/// A cloud provider region.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ServerRegion {
    pub slug: String,
    pub display_name: String,
}

/// Hardware specifications for a server size.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ServerSpecs {
    pub vcpus: u32,
    pub memory_mb: u64,
    pub disk_gb: u64,
}

/// A cloud provider server size/plan.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ServerSize {
    pub slug: String,
    pub display_name: String,
    pub specs: ServerSpecs,
    pub price_monthly: f64,
    pub available_regions: Vec<String>,
}

/// Info about a server from the cloud provider API.
#[derive(Debug, Clone)]
pub struct ProviderServerInfo {
    pub provider_id: String,
    pub public_ipv4: Option<String>,
}

/// Reference to an SSH public key prepared for server creation.
///
/// DigitalOcean, Hetzner and Vultr register the key first and reference it by
/// id; Linode inlines the raw public key at instance creation. `create_value`
/// holds whichever the provider's create call expects, while `registered_id` is
/// `Some` only when a provider-side key was created (so it can be torn down).
pub struct SshKeyRef {
    pub create_value: String,
    pub registered_id: Option<String>,
}

/// Parameters for adding a custom SSH server.
#[derive(Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AddCustomServerParams {
    pub name: String,
    pub ip: String,
    pub username: Option<String>,
    pub port: Option<u16>,
    pub password: Option<String>,
    pub sudo_password: Option<String>,
    /// OpenSSH public key of the SSH-agent identity to use for the initial
    /// connection (preferred over password). The private key stays in the agent.
    pub agent_public_key: Option<String>,
    /// Optional Cloudflare Tunnel zero-trust SSH configuration. When set, the
    /// server is provisioned with a tunnel and its public SSH port is closed.
    pub tunnel: Option<TunnelConfigParams>,
}

/// Parameters for adding a server via a cloud provider (from the frontend).
#[derive(Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AddProviderServerParams {
    pub name: String,
    pub integration_id: String,
    pub region_slug: String,
    pub size_slug: String,
    /// Optional Cloudflare Tunnel zero-trust SSH configuration. When set, the
    /// server is provisioned with a tunnel and its public SSH port is closed.
    pub tunnel: Option<TunnelConfigParams>,
}

/// Desired Cloudflare Tunnel configuration, collected when adding a server.
#[derive(Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TunnelConfigParams {
    /// Cloudflare integration that owns the zone.
    pub integration_id: String,
    /// DNS zone id the SSH hostname lives in.
    pub zone_id: String,
    /// DNS zone name, e.g. `example.com`.
    pub zone_name: String,
    /// Subdomain for SSH access, e.g. `ssh`.
    pub ssh_subdomain: String,
}

/// Parameters for creating a server at a cloud provider.
pub struct CreateServerParams {
    pub token: String,
    pub name: String,
    pub region_slug: String,
    pub size_slug: String,
    pub image: String,
    /// SSH key to authorize on the new server: a registered key id (DigitalOcean,
    /// Hetzner, Vultr) or the raw public key (Linode). See [`SshKeyRef`].
    pub ssh_key_ref: Option<String>,
}
