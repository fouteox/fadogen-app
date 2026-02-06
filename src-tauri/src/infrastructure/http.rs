//! HTTP client factory and utilities.

use crate::error::{AppError, Result};
use reqwest::Client;
use serde::de::DeserializeOwned;
use std::time::Duration;

const USER_AGENT: &str = "Spin/1.0";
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
                if attempt < retry_delays.len() {
                    log::debug!(
                        "[HTTP] Attempt {} failed: {}, retrying...",
                        attempt + 1,
                        e
                    );
                    tokio::time::sleep(retry_delays[attempt]).await;
                    last_error = Some(e);
                } else {
                    return Err(AppError::Download(format!(
                        "Failed to fetch {}: {}",
                        url,
                        last_error.unwrap_or(e)
                    )));
                }
            }
        }
    }

    unreachable!()
}
