//! Derives the DNS-01 provider of a hostname from the NS records of its zone.
//!
//! The derivation walks up the labels of the hostname until a name carries NS
//! records, the apex of its zone, then maps those nameservers to a host.
//! Resolution goes through [`NameserverLookup`], so tests run offline.

use thiserror::Error;

use super::nameservers::{NameserverHost, host_of_nameservers};
use super::provider::{Dns01Provider, DnsHost, UnservedReason};

/// What a name answers to an NS query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NsAnswer {
    /// The name is the apex of a zone served by these nameservers.
    Delegated(Vec<String>),
    /// The name is no apex: it does not exist, carries no NS record, or is
    /// an alias.
    NotDelegated,
}

/// Why an NS query failed.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum NsLookupError {
    #[error("the DNS query timed out")]
    Timeout,
    #[error("{0}")]
    Failed(String),
}

/// The seam of NS resolution.
pub trait NameserverLookup: Send + Sync {
    /// Queries the NS records owned by `name`, given without trailing dot.
    fn nameservers(
        &self,
        name: &str,
    ) -> impl Future<Output = Result<NsAnswer, NsLookupError>> + Send;
}

/// The DNS-01 provider of a hostname, and the apex of the zone it serves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dns01Derivation {
    pub provider: Dns01Provider,
    pub zone: String,
}

/// Why no DNS-01 provider serves a hostname.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum Dns01Refusal {
    #[error(
        "the zone {zone} is hosted by {host}, which Fadogen does not serve for DNS-01: {reason}"
    )]
    UnservedHost {
        zone: String,
        host: DnsHost,
        reason: UnservedReason,
    },
    #[error("the zone {zone} is served by unrecognized nameservers: {}", nameservers.join(", "))]
    UnknownHost {
        zone: String,
        nameservers: Vec<String>,
    },
    #[error("the zone {zone} is served by nameservers of several hosts: {}", nameservers.join(", "))]
    MixedHosts {
        zone: String,
        nameservers: Vec<String>,
    },
    #[error("resolving the nameservers of {name} failed: {cause}")]
    ResolutionFailed { name: String, cause: NsLookupError },
    #[error("no zone carrying NS records was found for {hostname}")]
    ZoneNotFound { hostname: String },
}

/// Derives the DNS-01 provider of `hostname`. The walk stops at the first
/// name carrying NS records, at the first failed query, and before a single
/// label, so a top-level domain is never taken for the zone.
pub async fn derive_dns01_provider(
    lookup: &impl NameserverLookup,
    hostname: &str,
) -> Result<Dns01Derivation, Dns01Refusal> {
    let zone_not_found = || Dns01Refusal::ZoneNotFound {
        hostname: hostname.to_owned(),
    };
    let normalized = hostname
        .strip_suffix('.')
        .unwrap_or(hostname)
        .to_ascii_lowercase();
    let labels: Vec<&str> = normalized.split('.').collect();
    if labels.iter().any(|label| label.is_empty()) {
        return Err(zone_not_found());
    }
    for start in 0..labels.len().saturating_sub(1) {
        let name = labels[start..].join(".");
        let answer =
            lookup
                .nameservers(&name)
                .await
                .map_err(|cause| Dns01Refusal::ResolutionFailed {
                    name: name.clone(),
                    cause,
                })?;
        if let NsAnswer::Delegated(nameservers) = answer {
            return provider_of_zone(name, nameservers);
        }
    }
    Err(zone_not_found())
}

fn provider_of_zone(
    zone: String,
    nameservers: Vec<String>,
) -> Result<Dns01Derivation, Dns01Refusal> {
    match host_of_nameservers(&nameservers) {
        NameserverHost::Host(host) => match host.dns01_provider() {
            Ok(provider) => Ok(Dns01Derivation { provider, zone }),
            Err(reason) => Err(Dns01Refusal::UnservedHost { zone, host, reason }),
        },
        NameserverHost::Unknown => Err(Dns01Refusal::UnknownHost { zone, nameservers }),
        NameserverHost::Mixed => Err(Dns01Refusal::MixedHosts { zone, nameservers }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;

    /// Answers scripted per name, and records every name queried. A name
    /// without a script fails the test.
    #[derive(Default)]
    struct ScriptedLookup {
        answers: HashMap<&'static str, Result<NsAnswer, NsLookupError>>,
        queried: Mutex<Vec<String>>,
    }

    impl ScriptedLookup {
        fn answer(mut self, name: &'static str, answer: Result<NsAnswer, NsLookupError>) -> Self {
            self.answers.insert(name, answer);
            self
        }

        fn queried(&self) -> Vec<String> {
            self.queried.lock().expect("queried lock").clone()
        }
    }

    impl NameserverLookup for ScriptedLookup {
        async fn nameservers(&self, name: &str) -> Result<NsAnswer, NsLookupError> {
            self.queried
                .lock()
                .expect("queried lock")
                .push(name.to_owned());
            self.answers
                .get(name)
                .cloned()
                .unwrap_or_else(|| panic!("unscripted NS query for {name}"))
        }
    }

    fn delegated(nameservers: &[&str]) -> Result<NsAnswer, NsLookupError> {
        Ok(NsAnswer::Delegated(
            nameservers.iter().map(|ns| (*ns).to_owned()).collect(),
        ))
    }

    const CLOUDFLARE: &[&str] = &["ada.ns.cloudflare.com.", "bob.ns.cloudflare.com."];

    #[tokio::test]
    async fn a_hostname_at_the_apex_of_its_zone_queries_only_itself() {
        let lookup = ScriptedLookup::default().answer("example.com", delegated(CLOUDFLARE));

        let derivation = derive_dns01_provider(&lookup, "example.com").await;

        assert_eq!(
            derivation,
            Ok(Dns01Derivation {
                provider: Dns01Provider::Cloudflare,
                zone: "example.com".to_owned(),
            })
        );
        assert_eq!(lookup.queried(), ["example.com"]);
    }

    #[tokio::test]
    async fn a_subdomain_walks_up_to_the_apex_of_its_zone() {
        let lookup = ScriptedLookup::default()
            .answer("app.eu.example.com", Ok(NsAnswer::NotDelegated))
            .answer("eu.example.com", Ok(NsAnswer::NotDelegated))
            .answer("example.com", delegated(CLOUDFLARE));

        let derivation = derive_dns01_provider(&lookup, "App.EU.example.com.").await;

        assert_eq!(
            derivation,
            Ok(Dns01Derivation {
                provider: Dns01Provider::Cloudflare,
                zone: "example.com".to_owned(),
            })
        );
        assert_eq!(
            lookup.queried(),
            ["app.eu.example.com", "eu.example.com", "example.com"]
        );
    }

    #[tokio::test]
    async fn a_delegated_subzone_is_its_own_zone() {
        let lookup = ScriptedLookup::default()
            .answer("app.eu.example.com", Ok(NsAnswer::NotDelegated))
            .answer("eu.example.com", delegated(CLOUDFLARE));

        let derivation = derive_dns01_provider(&lookup, "app.eu.example.com").await;

        assert_eq!(
            derivation.map(|derivation| derivation.zone),
            Ok("eu.example.com".to_owned())
        );
    }

    #[tokio::test]
    async fn a_failed_query_stops_the_walk() {
        let lookup =
            ScriptedLookup::default().answer("app.example.com", Err(NsLookupError::Timeout));

        let derivation = derive_dns01_provider(&lookup, "app.example.com").await;

        assert_eq!(
            derivation,
            Err(Dns01Refusal::ResolutionFailed {
                name: "app.example.com".to_owned(),
                cause: NsLookupError::Timeout,
            })
        );
        assert_eq!(lookup.queried(), ["app.example.com"]);
    }

    #[tokio::test]
    async fn a_server_failure_is_a_resolution_failure() {
        let lookup = ScriptedLookup::default()
            .answer("app.example.com", Ok(NsAnswer::NotDelegated))
            .answer(
                "example.com",
                Err(NsLookupError::Failed("SERVFAIL".to_owned())),
            );

        let derivation = derive_dns01_provider(&lookup, "app.example.com").await;

        assert_eq!(
            derivation,
            Err(Dns01Refusal::ResolutionFailed {
                name: "example.com".to_owned(),
                cause: NsLookupError::Failed("SERVFAIL".to_owned()),
            })
        );
    }

    #[tokio::test]
    async fn the_walk_never_queries_a_top_level_domain() {
        let lookup = ScriptedLookup::default()
            .answer("app.example.com", Ok(NsAnswer::NotDelegated))
            .answer("example.com", Ok(NsAnswer::NotDelegated));

        let derivation = derive_dns01_provider(&lookup, "app.example.com").await;

        assert_eq!(
            derivation,
            Err(Dns01Refusal::ZoneNotFound {
                hostname: "app.example.com".to_owned(),
            })
        );
        assert_eq!(lookup.queried(), ["app.example.com", "example.com"]);
    }

    #[tokio::test]
    async fn a_single_label_or_empty_hostname_has_no_zone() {
        for hostname in ["localhost", "", ".", "example..com"] {
            let lookup = ScriptedLookup::default();

            let derivation = derive_dns01_provider(&lookup, hostname).await;

            assert_eq!(
                derivation,
                Err(Dns01Refusal::ZoneNotFound {
                    hostname: hostname.to_owned(),
                }),
                "{hostname:?}"
            );
            assert!(lookup.queried().is_empty(), "{hostname:?}");
        }
    }

    #[tokio::test]
    async fn a_hetzner_zone_is_refused_with_its_reason() {
        let lookup = ScriptedLookup::default().answer(
            "example.com",
            delegated(&[
                "hydrogen.ns.hetzner.com.",
                "oxygen.ns.hetzner.com.",
                "helium.ns.hetzner.de.",
            ]),
        );

        let refusal = derive_dns01_provider(&lookup, "example.com")
            .await
            .expect_err("Hetzner is refused");

        assert_eq!(
            refusal,
            Dns01Refusal::UnservedHost {
                zone: "example.com".to_owned(),
                host: DnsHost::Hetzner,
                reason: UnservedReason::NoZoneScopedToken,
            }
        );
        assert!(
            refusal
                .to_string()
                .contains("cannot be limited to one zone"),
            "{refusal}"
        );
    }

    #[tokio::test]
    async fn a_recognized_host_without_a_module_is_named() {
        let lookup = ScriptedLookup::default().answer(
            "example.com",
            delegated(&[
                "ns1.digitalocean.com.",
                "ns2.digitalocean.com.",
                "ns3.digitalocean.com.",
            ]),
        );

        let derivation = derive_dns01_provider(&lookup, "example.com").await;

        assert_eq!(
            derivation,
            Err(Dns01Refusal::UnservedHost {
                zone: "example.com".to_owned(),
                host: DnsHost::DigitalOcean,
                reason: UnservedReason::NoModuleInImage,
            })
        );
    }

    #[tokio::test]
    async fn unrecognized_nameservers_are_listed() {
        let lookup = ScriptedLookup::default().answer(
            "example.com",
            delegated(&["ns1.example.net.", "ns2.example.net."]),
        );

        let derivation = derive_dns01_provider(&lookup, "example.com").await;

        assert_eq!(
            derivation,
            Err(Dns01Refusal::UnknownHost {
                zone: "example.com".to_owned(),
                nameservers: vec!["ns1.example.net.".to_owned(), "ns2.example.net.".to_owned()],
            })
        );
    }

    #[tokio::test]
    async fn nameservers_of_two_hosts_are_refused() {
        let lookup = ScriptedLookup::default().answer(
            "example.com",
            delegated(&["ada.ns.cloudflare.com.", "ns1.digitalocean.com."]),
        );

        let derivation = derive_dns01_provider(&lookup, "example.com").await;

        assert_eq!(
            derivation,
            Err(Dns01Refusal::MixedHosts {
                zone: "example.com".to_owned(),
                nameservers: vec![
                    "ada.ns.cloudflare.com.".to_owned(),
                    "ns1.digitalocean.com.".to_owned()
                ],
            })
        );
    }
}
