//! DNS resolution utilities.
//!
//! Uses hickory-resolver to bypass the OS DNS cache and query DNS servers directly.
//! This prevents negative caching (NXDOMAIN) when cloudflared tunnel URLs are not yet propagated.

use log::{info, warn};

/// Waits for DNS propagation of a hostname by polling directly (bypassing OS cache).
///
/// Best-effort: logs a warning on timeout but never returns an error.
pub async fn wait_for_dns_propagation(hostname: &str, max_attempts: u32, interval_ms: u64) {
    for attempt in 1..=max_attempts {
        if check_dns_resolution(hostname).await {
            info!(
                "[DNS] {} resolved after {} attempt(s)",
                hostname, attempt
            );
            return;
        }
        if attempt < max_attempts {
            tokio::time::sleep(std::time::Duration::from_millis(interval_ms)).await;
        }
    }
    warn!(
        "[DNS] {} did not resolve after {} attempts (~{}ms) — proceeding anyway",
        hostname,
        max_attempts,
        max_attempts as u64 * interval_ms
    );
}

/// Attempts a single DNS lookup, bypassing the OS cache.
async fn check_dns_resolution(hostname: &str) -> bool {
    let resolver = match hickory_resolver::Resolver::builder_tokio() {
        Ok(builder) => builder.build(),
        Err(e) => {
            warn!("[DNS] Failed to create resolver: {}", e);
            return false;
        }
    };

    resolver.lookup_ip(hostname).await.is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_check_dns_known_domain() {
        assert!(check_dns_resolution("example.com.").await);
    }

    #[tokio::test]
    async fn test_check_dns_nonexistent_domain() {
        assert!(!check_dns_resolution("this-domain-does-not-exist-1234567890.invalid.").await);
    }

    #[tokio::test]
    async fn test_wait_for_dns_propagation_known_domain() {
        // Should resolve on first attempt
        wait_for_dns_propagation("example.com.", 3, 100).await;
    }

    #[tokio::test]
    async fn test_wait_for_dns_propagation_nonexistent_domain() {
        // Should exhaust attempts without panicking
        wait_for_dns_propagation("this-domain-does-not-exist-1234567890.invalid.", 2, 50).await;
    }
}
