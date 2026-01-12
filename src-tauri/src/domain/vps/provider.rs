//! VPS provider trait - abstraction for server operations across providers.

use super::error::VpsError;
use super::model::{CreateServerRequest, ServerInfo, ServerRegion, ServerSize};
use async_trait::async_trait;
use std::time::Duration;

/// Trait for VPS provider implementations.
///
/// Each cloud provider (DigitalOcean, Hetzner, Vultr, Linode) implements
/// this trait to provide a unified interface for server operations.
///
/// # Example
///
/// ```ignore
/// let provider = DigitalOceanProvider::new();
/// let regions = provider.list_regions(&credentials).await?;
/// let sizes = provider.list_sizes(&credentials).await?;
///
/// let server = provider.create_server(&credentials, CreateServerRequest::new(
///     "my-server",
///     "nyc1",
///     "s-1vcpu-1gb",
///     "debian-12-x64",
///     "ssh-key-id",
/// )).await?;
///
/// let server = provider.wait_for_server_active(&credentials, &server.id, Duration::from_secs(300)).await?;
/// println!("Server ready at {}", server.public_ipv4.unwrap());
/// ```
#[async_trait]
pub trait VpsProvider: Send + Sync {
    /// Returns the provider name for logging and error messages.
    fn name(&self) -> &'static str;

    /// Lists available server regions.
    async fn list_regions(&self, credentials: &Credentials) -> Result<Vec<ServerRegion>, VpsError>;

    /// Lists available server sizes/plans.
    async fn list_sizes(&self, credentials: &Credentials) -> Result<Vec<ServerSize>, VpsError>;

    /// Gets the latest Debian image slug.
    ///
    /// This returns the slug for the latest stable Debian image,
    /// which is the recommended OS for server provisioning.
    async fn get_latest_debian_image(&self, credentials: &Credentials) -> Result<String, VpsError>;

    /// Creates a new server.
    ///
    /// This initiates server creation but does not wait for completion.
    /// Use `wait_for_server_active` to wait for the server to be ready.
    async fn create_server(
        &self,
        credentials: &Credentials,
        request: CreateServerRequest,
    ) -> Result<ServerInfo, VpsError>;

    /// Gets server information by ID.
    async fn get_server(
        &self,
        credentials: &Credentials,
        server_id: &str,
    ) -> Result<ServerInfo, VpsError>;

    /// Waits for a server to become active with an IP address.
    ///
    /// # Arguments
    /// * `credentials` - Provider credentials
    /// * `server_id` - The server ID to wait for
    /// * `timeout` - Maximum time to wait
    ///
    /// # Returns
    /// The server info once it's active, or `VpsError::Timeout` if it takes too long.
    async fn wait_for_server_active(
        &self,
        credentials: &Credentials,
        server_id: &str,
        timeout: Duration,
    ) -> Result<ServerInfo, VpsError> {
        let start = std::time::Instant::now();
        let poll_interval = Duration::from_secs(5);

        loop {
            if start.elapsed() > timeout {
                return Err(VpsError::Timeout(format!(
                    "Server {} did not become active within {:?}",
                    server_id, timeout
                )));
            }

            let server = self.get_server(credentials, server_id).await?;

            if server.status.is_ready() && server.public_ipv4.is_some() {
                return Ok(server);
            }

            if server.status.is_failed() {
                return Err(VpsError::CreationFailed(format!(
                    "Server {} entered error state",
                    server_id
                )));
            }

            tokio::time::sleep(poll_interval).await;
        }
    }

    /// Deletes a server.
    async fn delete_server(
        &self,
        credentials: &Credentials,
        server_id: &str,
    ) -> Result<(), VpsError>;

    /// Uploads an SSH public key.
    ///
    /// # Returns
    /// The provider-specific SSH key ID.
    async fn upload_ssh_key(
        &self,
        credentials: &Credentials,
        name: &str,
        public_key: &str,
    ) -> Result<String, VpsError>;
}

/// Credentials for authenticating with VPS providers.
///
/// All supported VPS providers use bearer token authentication.
#[derive(Debug, Clone)]
pub enum Credentials {
    /// Bearer token authentication.
    BearerToken(String),
}

impl Credentials {
    /// Creates bearer token credentials.
    pub fn bearer(token: impl Into<String>) -> Self {
        Self::BearerToken(token.into())
    }

    /// Returns the token value.
    pub fn token(&self) -> &str {
        match self {
            Self::BearerToken(token) => token,
        }
    }
}
