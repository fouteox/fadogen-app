//! DNS resolution, NS lookup and tunnel readiness utilities.
//!
//! Uses hickory-resolver with Cloudflare DNS (1.1.1.1 / 1.0.0.1) instead of the system resolver.
//! This ensures reliable resolution even on networks where the local DNS cannot resolve
//! trycloudflare.com subdomains, such as mobile hotspots, and keeps a VPN or split-horizon
//! resolver from answering NS queries with internal nameservers.

use super::http::reqwest;
use crate::domain::dns01::derivation::{NameserverLookup, NsAnswer, NsLookupError};
use hickory_resolver::Resolver;
use hickory_resolver::config::{CLOUDFLARE, ResolverConfig};
use hickory_resolver::lookup::Lookup;
use hickory_resolver::net::runtime::TokioRuntimeProvider;
use hickory_resolver::net::{DnsError, NetError};
use hickory_resolver::proto::rr::{Name, RData, RecordType};
use log::{debug, info, warn};
use std::time::Duration;

/// Builds a resolver that queries Cloudflare DNS directly.
fn cloudflare_dns_resolver() -> Result<Resolver<TokioRuntimeProvider>, NetError> {
    Resolver::builder_with_config(
        ResolverConfig::udp_and_tcp(&CLOUDFLARE),
        TokioRuntimeProvider::default(),
    )
    .build()
}

/// [`NameserverLookup`] that queries Cloudflare DNS directly.
#[expect(dead_code, reason = "the site link of #261 consumes it")]
pub struct CloudflareNameserverLookup {
    resolver: Resolver<TokioRuntimeProvider>,
}

impl CloudflareNameserverLookup {
    #[expect(dead_code, reason = "the site link of #261 consumes it")]
    pub fn new() -> Result<Self, NetError> {
        Ok(Self {
            resolver: cloudflare_dns_resolver()?,
        })
    }
}

impl NameserverLookup for CloudflareNameserverLookup {
    async fn nameservers(&self, name: &str) -> Result<NsAnswer, NsLookupError> {
        let queried = Name::from_ascii(format!("{name}."))
            .map_err(|e| NsLookupError::Failed(e.to_string()))?;
        let lookup = self.resolver.lookup(queried.clone(), RecordType::NS).await;
        ns_answer(&queried, lookup)
    }
}

/// Reads the answer to an NS query for `queried`. Only NS records owned by
/// `queried` itself count: a CNAME followed by the resolver would otherwise
/// lend `queried` the nameservers of its target. A name that does not exist
/// or carries no NS record is no apex, and any other error is a failure.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "the site link of #261 consumes it")
)]
fn ns_answer(queried: &Name, lookup: Result<Lookup, NetError>) -> Result<NsAnswer, NsLookupError> {
    match lookup {
        Ok(lookup) => {
            let nameservers: Vec<String> = lookup
                .answers()
                .iter()
                .filter(|record| record.name == *queried)
                .filter_map(|record| match &record.data {
                    RData::NS(ns) => Some(ns.0.to_string()),
                    _ => None,
                })
                .collect();
            if nameservers.is_empty() {
                Ok(NsAnswer::NotDelegated)
            } else {
                Ok(NsAnswer::Delegated(nameservers))
            }
        }
        Err(NetError::Dns(DnsError::NoRecordsFound(_))) => Ok(NsAnswer::NotDelegated),
        Err(NetError::Timeout) => Err(NsLookupError::Timeout),
        Err(e) => Err(NsLookupError::Failed(e.to_string())),
    }
}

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
    let resolver = match cloudflare_dns_resolver() {
        Ok(r) => r,
        Err(e) => {
            warn!("[DNS] Failed to build Cloudflare resolver: {e}, skipping DNS wait");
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
        "[DNS] {hostname} did not resolve after {max_attempts} attempts (~{}ms), proceeding anyway",
        max_attempts as u64 * interval_ms
    );
}

/// Waits for the tunnel to be HTTP-reachable.
///
/// Sends GET requests to `https://{hostname}/` and considers any HTTP response
/// (2xx, 3xx, 4xx, 5xx) as success, only connection errors count as failure.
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
        "[Tunnel] {hostname} not HTTP-reachable after {max_attempts} attempts, proceeding anyway"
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

    use hickory_resolver::net::NoRecords;
    use hickory_resolver::proto::op::{Query, ResponseCode};
    use hickory_resolver::proto::rr::Record;
    use hickory_resolver::proto::rr::rdata::{CNAME, NS};

    fn name(name: &str) -> Name {
        Name::from_ascii(name).expect("valid name")
    }

    fn ns_lookup(queried: &str, records: Vec<Record>) -> Result<Lookup, NetError> {
        Ok(Lookup::new_with_max_ttl(
            Query::query(name(queried), RecordType::NS),
            records,
        ))
    }

    fn ns_record(owner: &str, nameserver: &str) -> Record {
        Record::from_rdata(name(owner), 300, RData::NS(NS(name(nameserver))))
    }

    fn no_records(queried: &str, code: ResponseCode) -> Result<Lookup, NetError> {
        Err(NetError::Dns(DnsError::NoRecordsFound(NoRecords::new(
            Query::query(name(queried), RecordType::NS),
            code,
        ))))
    }

    #[test]
    fn ns_records_owned_by_the_queried_name_delegate_it() {
        let answer = ns_answer(
            &name("example.com."),
            ns_lookup(
                "example.com.",
                vec![
                    ns_record("example.com.", "ada.ns.cloudflare.com."),
                    ns_record("Example.COM.", "bob.ns.cloudflare.com."),
                ],
            ),
        );

        assert_eq!(
            answer,
            Ok(NsAnswer::Delegated(vec![
                "ada.ns.cloudflare.com.".to_owned(),
                "bob.ns.cloudflare.com.".to_owned(),
            ]))
        );
    }

    #[test]
    fn ns_records_of_a_cname_target_do_not_delegate_the_alias() {
        let answer = ns_answer(
            &name("www.example.com."),
            ns_lookup(
                "www.example.com.",
                vec![
                    Record::from_rdata(
                        name("www.example.com."),
                        300,
                        RData::CNAME(CNAME(name("example.net."))),
                    ),
                    ns_record("example.net.", "ns1.digitalocean.com."),
                ],
            ),
        );

        assert_eq!(answer, Ok(NsAnswer::NotDelegated));
    }

    #[test]
    fn a_name_without_ns_records_is_no_apex() {
        let answer = ns_answer(
            &name("app.example.com."),
            no_records("app.example.com.", ResponseCode::NoError),
        );

        assert_eq!(answer, Ok(NsAnswer::NotDelegated));
    }

    #[test]
    fn a_name_that_does_not_exist_is_no_apex() {
        let answer = ns_answer(
            &name("app.example.com."),
            no_records("app.example.com.", ResponseCode::NXDomain),
        );

        assert_eq!(answer, Ok(NsAnswer::NotDelegated));
    }

    #[test]
    fn a_timeout_is_reported_as_such() {
        let answer = ns_answer(&name("example.com."), Err(NetError::Timeout));

        assert_eq!(answer, Err(NsLookupError::Timeout));
    }

    #[test]
    fn a_server_failure_is_a_failed_lookup() {
        let answer = ns_answer(
            &name("example.com."),
            Err(NetError::Dns(DnsError::ResponseCode(
                ResponseCode::ServFail,
            ))),
        );

        assert!(
            matches!(answer, Err(NsLookupError::Failed(_))),
            "{answer:?}"
        );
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
