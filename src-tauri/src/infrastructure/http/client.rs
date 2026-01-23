//! HTTP client with retry logic for cloud provider APIs.
//!
//! This module is scaffolding for Phase 6+ (DNS/VPS providers).

#![allow(dead_code)]

use reqwest::{header::HeaderMap, Client, Response};
use serde::de::DeserializeOwned;
use std::time::Duration;
use thiserror::Error;

/// HTTP client errors.
#[derive(Debug, Error)]
pub enum HttpError {
    #[error("Request failed: {0}")]
    Request(#[from] reqwest::Error),

    #[error("Authentication failed (401)")]
    Unauthorized,

    #[error("Forbidden (403)")]
    Forbidden,

    #[error("Not found (404)")]
    NotFound,

    #[error("Rate limited (429). Retry after {retry_after:?}")]
    RateLimited { retry_after: Option<u64> },

    #[error("Server error ({status}): {message}")]
    ServerError { status: u16, message: String },

    #[error("Deserialization failed: {0}")]
    Deserialization(String),

    #[error("Max retries exceeded")]
    MaxRetriesExceeded,
}

/// Configuration for HTTP client.
#[derive(Debug, Clone)]
pub struct HttpClientConfig {
    pub timeout: Duration,
    pub max_retries: u32,
    pub retry_delay: Duration,
    pub user_agent: String,
}

impl Default for HttpClientConfig {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(30),
            max_retries: 3,
            retry_delay: Duration::from_millis(500),
            user_agent: "Fadogen/1.0".to_string(),
        }
    }
}

/// HTTP client with retry logic for cloud provider APIs.
#[derive(Debug, Clone)]
pub struct HttpClient {
    client: Client,
    config: HttpClientConfig,
}

impl Default for HttpClient {
    fn default() -> Self {
        Self::new()
    }
}

impl HttpClient {
    /// Creates a new HTTP client with default configuration.
    pub fn new() -> Self {
        Self::with_config(HttpClientConfig::default())
    }

    /// Creates a new HTTP client with custom configuration.
    pub fn with_config(config: HttpClientConfig) -> Self {
        let client = Client::builder()
            .timeout(config.timeout)
            .user_agent(&config.user_agent)
            .build()
            .expect("Failed to build HTTP client");

        Self { client, config }
    }

    /// Performs a GET request with retry logic.
    pub async fn get<T: DeserializeOwned>(&self, url: &str) -> Result<T, HttpError> {
        self.get_with_headers(url, HeaderMap::new()).await
    }

    /// Performs a GET request with custom headers.
    pub async fn get_with_headers<T: DeserializeOwned>(
        &self,
        url: &str,
        headers: HeaderMap,
    ) -> Result<T, HttpError> {
        let response = self.execute_with_retry(|| {
            self.client.get(url).headers(headers.clone()).send()
        }).await?;

        self.parse_response(response).await
    }

    /// Performs a GET request and returns raw bytes (for binary content).
    pub async fn get_bytes(&self, url: &str) -> Result<Vec<u8>, HttpError> {
        self.get_bytes_with_headers(url, HeaderMap::new()).await
    }

    /// Performs a GET request with custom headers and returns raw bytes.
    pub async fn get_bytes_with_headers(
        &self,
        url: &str,
        headers: HeaderMap,
    ) -> Result<Vec<u8>, HttpError> {
        let response = self
            .execute_with_retry(|| self.client.get(url).headers(headers.clone()).send())
            .await?;

        self.check_status(&response)?;

        response
            .bytes()
            .await
            .map(|b| b.to_vec())
            .map_err(HttpError::Request)
    }

    /// Performs a POST request with JSON body.
    pub async fn post<B: serde::Serialize, T: DeserializeOwned>(
        &self,
        url: &str,
        headers: HeaderMap,
        body: &B,
    ) -> Result<T, HttpError> {
        let response = self.execute_with_retry(|| {
            self.client
                .post(url)
                .headers(headers.clone())
                .json(body)
                .send()
        }).await?;

        self.parse_response(response).await
    }

    /// Performs a DELETE request.
    pub async fn delete(&self, url: &str, headers: HeaderMap) -> Result<(), HttpError> {
        let response = self.execute_with_retry(|| {
            self.client.delete(url).headers(headers.clone()).send()
        }).await?;

        // DELETE usually returns 204 No Content
        self.check_status(&response)?;
        Ok(())
    }

    /// Executes a request with retry logic for transient failures.
    async fn execute_with_retry<F, Fut>(&self, make_request: F) -> Result<Response, HttpError>
    where
        F: Fn() -> Fut,
        Fut: std::future::Future<Output = Result<Response, reqwest::Error>>,
    {
        let mut last_error = None;

        for attempt in 0..=self.config.max_retries {
            if attempt > 0 {
                let delay = self.config.retry_delay * attempt;
                tokio::time::sleep(delay).await;
            }

            match make_request().await {
                Ok(response) => {
                    // Check for rate limiting
                    if response.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
                        let retry_after = response
                            .headers()
                            .get("retry-after")
                            .and_then(|v| v.to_str().ok())
                            .and_then(|s| s.parse().ok());

                        if attempt < self.config.max_retries {
                            if let Some(secs) = retry_after {
                                tokio::time::sleep(Duration::from_secs(secs)).await;
                            }
                            continue;
                        }
                        return Err(HttpError::RateLimited { retry_after });
                    }

                    // Check for server errors that might be transient
                    if response.status().is_server_error() && attempt < self.config.max_retries {
                        last_error = Some(HttpError::ServerError {
                            status: response.status().as_u16(),
                            message: "Server error, retrying...".to_string(),
                        });
                        continue;
                    }

                    return Ok(response);
                }
                Err(e) => {
                    // Retry on connection errors
                    if e.is_connect() || e.is_timeout() {
                        last_error = Some(HttpError::Request(e));
                        continue;
                    }
                    return Err(HttpError::Request(e));
                }
            }
        }

        Err(last_error.unwrap_or(HttpError::MaxRetriesExceeded))
    }

    /// Checks response status and returns appropriate error.
    fn check_status(&self, response: &Response) -> Result<(), HttpError> {
        match response.status() {
            s if s.is_success() => Ok(()),
            reqwest::StatusCode::UNAUTHORIZED => Err(HttpError::Unauthorized),
            reqwest::StatusCode::FORBIDDEN => Err(HttpError::Forbidden),
            reqwest::StatusCode::NOT_FOUND => Err(HttpError::NotFound),
            reqwest::StatusCode::TOO_MANY_REQUESTS => {
                let retry_after = response
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.parse().ok());
                Err(HttpError::RateLimited { retry_after })
            }
            status => Err(HttpError::ServerError {
                status: status.as_u16(),
                message: format!("HTTP {}", status),
            }),
        }
    }

    /// Parses response body as JSON.
    async fn parse_response<T: DeserializeOwned>(
        &self,
        response: Response,
    ) -> Result<T, HttpError> {
        self.check_status(&response)?;

        response
            .json()
            .await
            .map_err(|e| HttpError::Deserialization(e.to_string()))
    }
}

/// Builder for creating HTTP requests with fluent API.
pub struct RequestBuilder<'a> {
    client: &'a HttpClient,
    url: String,
    headers: HeaderMap,
}

impl<'a> RequestBuilder<'a> {
    /// Creates a new request builder.
    pub fn new(client: &'a HttpClient, url: impl Into<String>) -> Self {
        Self {
            client,
            url: url.into(),
            headers: HeaderMap::new(),
        }
    }

    /// Adds a bearer token authorization header.
    pub fn bearer_auth(mut self, token: &str) -> Self {
        self.headers.insert(
            reqwest::header::AUTHORIZATION,
            format!("Bearer {}", token).parse().unwrap(),
        );
        self
    }

    /// Adds custom headers.
    pub fn headers(mut self, headers: HeaderMap) -> Self {
        self.headers.extend(headers);
        self
    }

    /// Adds a single header.
    pub fn header(mut self, key: &'static str, value: &str) -> Self {
        if let Ok(v) = value.parse() {
            self.headers.insert(key, v);
        }
        self
    }

    /// Executes a GET request.
    pub async fn get<T: DeserializeOwned>(self) -> Result<T, HttpError> {
        self.client.get_with_headers(&self.url, self.headers).await
    }

    /// Executes a POST request with JSON body.
    pub async fn post<B: serde::Serialize, T: DeserializeOwned>(
        self,
        body: &B,
    ) -> Result<T, HttpError> {
        self.client.post(&self.url, self.headers, body).await
    }

    /// Executes a DELETE request.
    pub async fn delete(self) -> Result<(), HttpError> {
        self.client.delete(&self.url, self.headers).await
    }

    /// Executes a GET request and returns raw bytes.
    pub async fn get_bytes(self) -> Result<Vec<u8>, HttpError> {
        self.client
            .get_bytes_with_headers(&self.url, self.headers)
            .await
    }
}

impl HttpClient {
    /// Creates a request builder for fluent API usage.
    pub fn request(&self, url: impl Into<String>) -> RequestBuilder<'_> {
        RequestBuilder::new(self, url)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default_config() {
        let config = HttpClientConfig::default();
        assert_eq!(config.timeout, Duration::from_secs(30));
        assert_eq!(config.max_retries, 3);
    }

    #[test]
    fn test_client_creation() {
        let client = HttpClient::new();
        assert_eq!(client.config.max_retries, 3);
    }
}
