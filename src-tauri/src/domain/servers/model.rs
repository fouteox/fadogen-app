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
    #[specta(type = u32)]
    pub memory_mb: u64,
    #[specta(type = u32)]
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
}

/// Parameters for adding a server via a cloud provider (from the frontend).
#[derive(Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AddProviderServerParams {
    pub name: String,
    pub integration_id: String,
    pub region_slug: String,
    pub size_slug: String,
}

/// Parameters for creating a server at a cloud provider.
pub struct CreateServerParams {
    pub token: String,
    pub name: String,
    pub region_slug: String,
    pub size_slug: String,
    pub image: String,
    pub ssh_key_id: Option<String>,
}
