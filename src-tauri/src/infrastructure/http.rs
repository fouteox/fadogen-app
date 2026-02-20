//! HTTP client factory and utilities.

pub use tauri_plugin_http::reqwest;

use self::reqwest::Client;
use crate::error::{AppError, Result};
use serde::de::DeserializeOwned;
use std::time::Duration;

const USER_AGENT: &str = concat!("Spin/", env!("CARGO_PKG_VERSION"));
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

const API_TIMEOUT: u64 = 30;

/// Creates an HTTP client suitable for API calls (30s timeout).
pub fn api_client() -> Result<Client> {
    create_download_client(API_TIMEOUT)
}

/// Sends a request and validates that the response status is successful.
pub async fn send_validated(
    request: reqwest::RequestBuilder,
    context: &str,
) -> Result<reqwest::Response> {
    let response = request
        .send()
        .await
        .map_err(|e| AppError::IntegrationValidation(format!("{context}: {e}")))?;
    if !response.status().is_success() {
        return Err(AppError::IntegrationValidation(format!(
            "{context}: HTTP {}",
            response.status()
        )));
    }
    Ok(response)
}

/// Fetches JSON from a URL and deserializes it, with automatic retry on transient failures.
pub async fn fetch_json<T: DeserializeOwned>(url: &str, timeout_secs: u64) -> Result<T> {
    let client = create_download_client(timeout_secs)?;
    let retry_delays = [Duration::from_millis(500), Duration::from_millis(1000)];
    let mut last_error = None;

    for attempt in 0..=retry_delays.len() {
        match client.get(url).send().await {
            Ok(response) => {
                if !response.status().is_success() {
                    let status = response.status();
                    if status.is_server_error() && attempt < retry_delays.len() {
                        log::debug!(
                            "[HTTP] Attempt {} failed with HTTP {}, retrying...",
                            attempt + 1,
                            status
                        );
                        tokio::time::sleep(retry_delays[attempt]).await;
                        continue;
                    }
                    return Err(AppError::Download(format!(
                        "HTTP {} fetching {}",
                        status, url
                    )));
                }
                return response.json().await.map_err(|e| {
                    AppError::Download(format!("Failed to parse JSON from {}: {}", url, e))
                });
            }
            Err(e) => {
                last_error = Some(e);
                if attempt < retry_delays.len() {
                    log::debug!(
                        "[HTTP] Attempt {} failed: {}, retrying...",
                        attempt + 1,
                        last_error.as_ref().unwrap()
                    );
                    tokio::time::sleep(retry_delays[attempt]).await;
                }
            }
        }
    }

    Err(AppError::Download(format!(
        "Failed to fetch {}: {}",
        url,
        last_error
            .map(|e| e.to_string())
            .unwrap_or_else(|| "unknown error".into())
    )))
}
