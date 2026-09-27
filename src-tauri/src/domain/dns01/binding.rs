//! Binds a site to DNS-01 when it is linked: the provider derived from its
//! hostname, the token its server holds for that zone, and the ACME email the
//! issuer registers with. The binding is part of the site's immutable
//! configuration, from which the site's TLS automation policy is rendered.

use thiserror::Error;

use super::derivation::{Dns01Derivation, Dns01Refusal};
use super::provider::{Dns01Credential, Dns01Provider};

/// Where the production Caddy's container sees the DNS-01 token files.
pub const CADDY_DNS01_DIR: &str = "/etc/caddy/dns01";

/// The DNS-01 binding of a linked site.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SiteDns01 {
    pub provider: Dns01Provider,
    pub zone: String,
    pub acme_email: String,
}

/// Why a site cannot take DNS-01.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum Dns01Error {
    #[error(transparent)]
    Derivation(#[from] Dns01Refusal),
    #[error("this server holds no {provider} DNS-01 token for the zone {zone}")]
    TokenMissing { provider: String, zone: String },
    #[error("DNS-01 needs the ACME email to be set")]
    AcmeEmailMissing,
}

/// What the link of a site taking DNS-01 learned before touching the team
/// blob: the derivation of its hostname's provider, and the ACME email of the
/// linking device.
#[derive(Debug, Clone)]
pub struct Dns01Request {
    pub derivation: Result<Dns01Derivation, Dns01Refusal>,
    pub acme_email: Option<String>,
}

/// Binds a site to DNS-01, or says why it cannot be.
pub fn bind_dns01(
    derivation: Result<Dns01Derivation, Dns01Refusal>,
    deposited: &[Dns01Credential],
    acme_email: Option<&str>,
) -> Result<SiteDns01, Dns01Error> {
    let Dns01Derivation { provider, zone } = derivation?;
    if !deposited
        .iter()
        .any(|credential| credential.provider == provider && credential.zone == zone)
    {
        return Err(Dns01Error::TokenMissing {
            provider: provider.to_string(),
            zone,
        });
    }
    let acme_email = require_acme_email(acme_email)?;
    Ok(SiteDns01 {
        provider,
        zone,
        acme_email: acme_email.to_string(),
    })
}

/// The ACME email every DNS-01 challenge registers with, trimmed, or the
/// refusal a device without one meets, when it links a site or deposits a token.
pub fn require_acme_email(acme_email: Option<&str>) -> Result<&str, Dns01Error> {
    acme_email
        .map(str::trim)
        .filter(|email| !email.is_empty())
        .ok_or(Dns01Error::AcmeEmailMissing)
}

/// The TLS automation policy of a site bound to DNS-01, for its hostname only.
pub fn tls_policy(domain: &str, dns01: &SiteDns01) -> serde_json::Value {
    serde_json::json!({
        "subjects": [domain],
        "issuers": [{
            "module": "acme",
            "email": dns01.acme_email,
            "challenges": {
                "dns": {
                    "provider": {
                        "name": dns01.provider.caddy_module(),
                        "api_token": format!(
                            "{{file.{CADDY_DNS01_DIR}/{}}}",
                            dns01.provider.token_path(&dns01.zone)
                        ),
                    }
                }
            }
        }]
    })
}

#[cfg(test)]
mod tests {
    use super::super::provider::{DnsHost, UnservedReason};
    use super::*;

    const EMAIL: &str = "ops@example.com";

    fn derived(zone: &str) -> Result<Dns01Derivation, Dns01Refusal> {
        Ok(Dns01Derivation {
            provider: Dns01Provider::Cloudflare,
            zone: zone.into(),
        })
    }

    fn deposited(zone: &str) -> Vec<Dns01Credential> {
        vec![Dns01Credential {
            provider: Dns01Provider::Cloudflare,
            zone: zone.into(),
        }]
    }

    #[test]
    fn a_derived_provider_with_its_token_and_the_email_binds() {
        assert_eq!(
            bind_dns01(
                derived("example.com"),
                &deposited("example.com"),
                Some(EMAIL)
            ),
            Ok(SiteDns01 {
                provider: Dns01Provider::Cloudflare,
                zone: "example.com".into(),
                acme_email: EMAIL.into(),
            })
        );
    }

    #[test]
    fn a_token_for_another_zone_does_not_bind() {
        assert_eq!(
            bind_dns01(
                derived("example.com"),
                &deposited("example.org"),
                Some(EMAIL)
            ),
            Err(Dns01Error::TokenMissing {
                provider: "Cloudflare".into(),
                zone: "example.com".into(),
            })
        );
        assert_eq!(
            bind_dns01(derived("example.com"), &[], Some(EMAIL)),
            Err(Dns01Error::TokenMissing {
                provider: "Cloudflare".into(),
                zone: "example.com".into(),
            })
        );
    }

    #[test]
    fn an_unserved_host_is_refused_before_the_token_and_the_email() {
        let refusal = Dns01Refusal::UnservedHost {
            zone: "example.com".into(),
            host: DnsHost::Hetzner,
            reason: UnservedReason::NoZoneScopedToken,
        };
        assert_eq!(
            bind_dns01(Err(refusal.clone()), &[], None),
            Err(Dns01Error::Derivation(refusal))
        );
    }

    #[test]
    fn a_missing_email_is_refused_once_the_token_is_there() {
        for email in [None, Some(""), Some("  ")] {
            assert_eq!(
                bind_dns01(derived("example.com"), &deposited("example.com"), email),
                Err(Dns01Error::AcmeEmailMissing),
                "{email:?}"
            );
        }
        assert_eq!(
            bind_dns01(derived("example.com"), &[], None),
            Err(Dns01Error::TokenMissing {
                provider: "Cloudflare".into(),
                zone: "example.com".into(),
            }),
            "the token is the first thing to fix on the server"
        );
    }

    #[test]
    fn the_email_is_bound_trimmed() {
        let bound = bind_dns01(
            derived("example.com"),
            &deposited("example.com"),
            Some(" ops@example.com\n"),
        )
        .unwrap();
        assert_eq!(bound.acme_email, EMAIL);
    }

    #[test]
    fn the_policy_names_the_token_file_and_never_a_token() {
        let policy = tls_policy(
            "app.example.com",
            &SiteDns01 {
                provider: Dns01Provider::Cloudflare,
                zone: "example.com".into(),
                acme_email: EMAIL.into(),
            },
        );
        assert_eq!(
            policy,
            serde_json::json!({
                "subjects": ["app.example.com"],
                "issuers": [{
                    "module": "acme",
                    "email": EMAIL,
                    "challenges": {
                        "dns": {
                            "provider": {
                                "name": "cloudflare",
                                "api_token": "{file./etc/caddy/dns01/cloudflare/example.com.token}"
                            }
                        }
                    }
                }]
            })
        );
    }
}
