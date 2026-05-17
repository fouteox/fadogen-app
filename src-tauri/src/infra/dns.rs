//! DNS resolution and tunnel readiness utilities.
//!
//! Uses hickory-resolver with Cloudflare DNS (1.1.1.1 / 1.0.0.1) instead of the system resolver.
//! This ensures reliable resolution even on networks where the local DNS cannot resolve
//! trycloudflare.com subdomains (e.g. mobile hotspots).

use super::http::reqwest;
use hickory_resolver::Resolver;
use hickory_resolver::config::{CLOUDFLARE, ResolverConfig};
use hickory_resolver::net::runtime::TokioRuntimeProvider;
use log::{debug, info, warn};
use std::time::Duration;

/// Waits for a tunnel to become fully reachable (DNS + HTTP).
///
/// Phase 1: DNS propagation via Cloudflare DNS.
/// Phase 2: HTTP health check to verify the tunnel responds.
///
/// Best-effort: logs warnings on timeout but never returns an error.
pub async fn wait_for_tunnel_ready(hostname: &str, max_attempts: u32, interval_ms: u64) {
    wait_for_dns_propagation(hostname, max_attempts, interval_ms).await;
    wait_for_http_reachable(hostname, max_attempts / 2, interval_ms * 2).await;
}

/// Waits for DNS propagation by polling Cloudflare DNS directly.
///
/// Best-effort: logs a warning on timeout but never returns an error.
async fn wait_for_dns_propagation(hostname: &str, max_attempts: u32, interval_ms: u64) {
    let provider = TokioRuntimeProvider::default();
    let resolver =
        match Resolver::builder_with_config(ResolverConfig::udp_and_tcp(&CLOUDFLARE), provider)
            .build()
        {
            Ok(r) => r,
            Err(e) => {
                warn!("[DNS] Failed to build Cloudflare resolver: {e} — skipping DNS wait");
                return;
            }
        };

    for attempt in 1..=max_attempts {
        if resolver.lookup_ip(hostname).await.is_ok() {
            info!("[DNS] {hostname} resolved after {attempt} attempt(s)");
            return;
        }
        if attempt < max_attempts {
            tokio::time::sleep(Duration::from_millis(interval_ms)).await;
        }
    }
    warn!(
        "[DNS] {hostname} did not resolve after {max_attempts} attempts (~{}ms) — proceeding anyway",
        max_attempts as u64 * interval_ms
    );
}

/// Waits for the tunnel to be HTTP-reachable.
///
/// Sends GET requests to `https://{hostname}/` and considers any HTTP response
/// (2xx, 3xx, 4xx, 5xx) as success — only connection errors count as failure.
async fn wait_for_http_reachable(hostname: &str, max_attempts: u32, interval_ms: u64) {
    let url = format!("https://{hostname}/");

    let client = match reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .connect_timeout(Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none())
        .danger_accept_invalid_certs(true)
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            warn!("[Tunnel] Failed to create HTTP client for health check: {e}");
            return;
        }
    };

    for attempt in 1..=max_attempts {
        match client.get(&url).send().await {
            Ok(resp) => {
                info!(
                    "[Tunnel] {hostname} reachable (HTTP {}) after {attempt} attempt(s)",
                    resp.status()
                );
                return;
            }
            Err(e) => {
                if attempt < max_attempts {
                    debug!("[Tunnel] {hostname} not reachable yet (attempt {attempt}): {e}");
                    tokio::time::sleep(Duration::from_millis(interval_ms)).await;
                }
            }
        }
    }

    warn!(
        "[Tunnel] {hostname} not HTTP-reachable after {max_attempts} attempts — proceeding anyway"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cloudflare_resolver() -> Resolver<TokioRuntimeProvider> {
        let provider = TokioRuntimeProvider::default();
        Resolver::builder_with_config(ResolverConfig::udp_and_tcp(&CLOUDFLARE), provider)
            .build()
            .expect("failed to build Cloudflare resolver")
    }

    #[tokio::test]
    async fn test_cloudflare_dns_known_domain() {
        let resolver = cloudflare_resolver();
        assert!(resolver.lookup_ip("example.com.").await.is_ok());
    }

    #[tokio::test]
    async fn test_cloudflare_dns_nonexistent_domain() {
        let resolver = cloudflare_resolver();
        assert!(
            resolver
                .lookup_ip("this-domain-does-not-exist-1234567890.invalid.")
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn test_wait_for_dns_propagation_known_domain() {
        wait_for_dns_propagation("example.com.", 3, 100).await;
    }

    #[tokio::test]
    async fn test_wait_for_dns_propagation_nonexistent_domain() {
        wait_for_dns_propagation("this-domain-does-not-exist-1234567890.invalid.", 2, 50).await;
    }

    #[tokio::test]
    async fn test_wait_for_http_reachable_known_host() {
        wait_for_http_reachable("example.com", 2, 100).await;
    }

    #[tokio::test]
    async fn test_wait_for_http_reachable_nonexistent_host() {
        wait_for_http_reachable("this-domain-does-not-exist-1234567890.invalid", 1, 50).await;
    }

    #[tokio::test]
    async fn test_wait_for_tunnel_ready_known_host() {
        wait_for_tunnel_ready("example.com.", 3, 100).await;
    }
}
