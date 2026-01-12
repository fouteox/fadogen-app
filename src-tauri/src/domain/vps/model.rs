//! VPS domain models.

use serde::{Deserialize, Serialize};

/// Server region information.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerRegion {
    /// Provider-specific region ID.
    pub id: String,
    /// Human-readable region name (e.g., "New York 1").
    pub name: String,
    /// Region slug for API calls (e.g., "nyc1").
    pub slug: String,
    /// Whether the region is available.
    pub available: bool,
}

/// Server size/plan information.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerSize {
    /// Provider-specific size ID.
    pub id: String,
    /// Size slug for API calls (e.g., "s-1vcpu-1gb").
    pub slug: String,
    /// Human-readable description (e.g., "Basic 1GB").
    pub description: String,
    /// Server specifications.
    pub specs: ServerSpecs,
    /// Monthly price in USD.
    pub price_monthly: f64,
    /// Available regions for this size.
    pub available_regions: Vec<String>,
}

impl ServerSize {
    /// Returns true if this size is available in the given region.
    pub fn is_available_in(&self, region_slug: &str) -> bool {
        self.available_regions.is_empty() || self.available_regions.contains(&region_slug.to_string())
    }
}

/// Server hardware specifications.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerSpecs {
    /// Number of vCPUs.
    pub vcpus: u32,
    /// Memory in MB.
    pub memory_mb: u32,
    /// Disk size in GB.
    pub disk_gb: u32,
}

impl ServerSpecs {
    /// Returns memory formatted as a string (e.g., "2 GB").
    pub fn memory_formatted(&self) -> String {
        if self.memory_mb >= 1024 {
            format!("{} GB", self.memory_mb / 1024)
        } else {
            format!("{} MB", self.memory_mb)
        }
    }

    /// Returns disk formatted as a string (e.g., "50 GB").
    pub fn disk_formatted(&self) -> String {
        format!("{} GB", self.disk_gb)
    }
}

/// Server provisioning status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServerProvisioningStatus {
    /// Server is being created.
    New,
    /// Server is active and running.
    Active,
    /// Server is powered off.
    Off,
    /// Server creation failed.
    Error,
    /// Server is being deleted.
    Deleting,
}

impl ServerProvisioningStatus {
    /// Returns true if the server is ready for use.
    pub fn is_ready(&self) -> bool {
        matches!(self, Self::Active)
    }

    /// Returns true if the server has failed.
    pub fn is_failed(&self) -> bool {
        matches!(self, Self::Error)
    }
}

/// Information about a provisioned server.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerInfo {
    /// Provider-specific server ID.
    pub id: String,
    /// Server name.
    pub name: String,
    /// Current provisioning status.
    pub status: ServerProvisioningStatus,
    /// Public IPv4 address (if assigned).
    pub public_ipv4: Option<String>,
    /// Public IPv6 address (if assigned).
    pub public_ipv6: Option<String>,
    /// Region slug.
    pub region: String,
    /// Size slug.
    pub size: String,
}

impl ServerInfo {
    /// Returns the primary IP address (IPv4 preferred).
    pub fn primary_ip(&self) -> Option<&str> {
        self.public_ipv4.as_deref().or(self.public_ipv6.as_deref())
    }
}

/// Request to create a new server.
#[derive(Debug, Clone)]
pub struct CreateServerRequest {
    /// Server name.
    pub name: String,
    /// Region slug.
    pub region: String,
    /// Size slug.
    pub size: String,
    /// OS image slug.
    pub image: String,
    /// SSH key ID to add to the server.
    pub ssh_key_id: String,
    /// Optional tags for the server.
    pub tags: Vec<String>,
}

impl CreateServerRequest {
    /// Creates a new server request with basic parameters.
    pub fn new(
        name: impl Into<String>,
        region: impl Into<String>,
        size: impl Into<String>,
        image: impl Into<String>,
        ssh_key_id: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            region: region.into(),
            size: size.into(),
            image: image.into(),
            ssh_key_id: ssh_key_id.into(),
            tags: vec![],
        }
    }

    /// Adds tags to the server request.
    pub fn with_tags(mut self, tags: Vec<String>) -> Self {
        self.tags = tags;
        self
    }
}
