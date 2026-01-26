//! HTTP client factory and utilities.

use crate::error::{AppError, Result};
use reqwest::Client;
use serde::de::DeserializeOwned;
use std::time::Duration;

const USER_AGENT: &str = "Fadogen/1.0";
const DEFAULT_CONNECT_TIMEOUT: u64 = 30;

/// Creates an HTTP client configured for file downloads.
pub fn create_download_client(timeout_secs: u64) -> Result<Client> {
    Client::builder()
        .timeout(Duration::from_secs(timeout_secs))
        .connect_timeout(Duration::from_secs(DEFAULT_CONNECT_TIMEOUT))
        .user_agent(USER_AGENT)
        .build()
        .map_err(|e| AppError::Download(format!("Failed to create HTTP client: {}", e)))
}

/// Fetches JSON from a URL and deserializes it.
pub async fn fetch_json<T: DeserializeOwned>(url: &str, timeout_secs: u64) -> Result<T> {
    let client = create_download_client(timeout_secs)?;
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|e| AppError::Download(format!("Failed to fetch {}: {}", url, e)))?;

    if !response.status().is_success() {
        return Err(AppError::Download(format!(
            "HTTP {} fetching {}",
            response.status(),
            url
        )));
    }

    response
        .json()
        .await
        .map_err(|e| AppError::Download(format!("Failed to parse JSON from {}: {}", url, e)))
}
