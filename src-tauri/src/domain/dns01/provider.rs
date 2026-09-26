//! The DNS-01 providers the production Caddy serves, and the DNS hosts
//! Fadogen recognizes from their nameservers.

/// A DNS-01 provider the production Caddy serves: its image carries the
/// `caddy-dns` module, and its API issues a token limited to the DNS of one
/// zone. Distinct from `IntegrationCapability::Dns`, which is the authority
/// of an integration's credential over zones. Serialized as its Caddy module.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum Dns01Provider {
    Cloudflare,
}

impl Dns01Provider {
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "the site link of #261 consumes it")
    )]
    pub const ALL: &'static [Self] = &[Self::Cloudflare];

    /// The module name in Caddy's `dns.providers` namespace.
    pub fn caddy_module(self) -> &'static str {
        match self {
            Self::Cloudflare => "cloudflare",
        }
    }

    /// The name of the file holding this provider's token in the production
    /// Caddy's configuration directory.
    pub fn token_file_name(self) -> String {
        format!("{}.token", self.caddy_module())
    }

    /// Whether the pinned module accepts `token` at its provisioning. The
    /// module quotes a refused value in its error, which Caddy returns and
    /// logs, so a token it would refuse never reaches the server.
    pub fn accepts_token(self, token: &str) -> bool {
        let charset = |s: &str| {
            s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        };
        match self {
            // `caddy-dns/cloudflare`: classic tokens of 35-50 characters, or
            // user and account tokens `cfut_` and `cfat_` of 32-256 more.
            Self::Cloudflare => match token
                .strip_prefix("cfut_")
                .or_else(|| token.strip_prefix("cfat_"))
            {
                Some(rest) if (32..=256).contains(&rest.len()) && charset(rest) => true,
                _ => (35..=50).contains(&token.len()) && charset(token),
            },
        }
    }
}

/// A DNS host recognized from the nameservers of a zone.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "the site link of #261 consumes it")
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DnsHost {
    Cloudflare,
    Hetzner,
    DigitalOcean,
    Vultr,
    Linode,
    Bunny,
}

/// Why a recognized DNS host is not a DNS-01 provider.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "the site link of #261 consumes it")
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnservedReason {
    /// The host's API issues no token limited to one zone: a Hetzner Cloud
    /// API token is scoped to a whole project, read or read and write, so the
    /// token that writes a TXT record also drives the project's servers and
    /// its other zones.
    NoZoneScopedToken,
    /// The production Caddy image carries no `caddy-dns` module for the host.
    NoModuleInImage,
}

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "the site link of #261 consumes it")
)]
impl DnsHost {
    /// The DNS-01 provider serving this host, or why none does.
    pub fn dns01_provider(self) -> Result<Dns01Provider, UnservedReason> {
        match self {
            Self::Cloudflare => Ok(Dns01Provider::Cloudflare),
            Self::Hetzner => Err(UnservedReason::NoZoneScopedToken),
            Self::DigitalOcean | Self::Vultr | Self::Linode | Self::Bunny => {
                Err(UnservedReason::NoModuleInImage)
            }
        }
    }
}

impl std::fmt::Display for DnsHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Cloudflare => "Cloudflare",
            Self::Hetzner => "Hetzner",
            Self::DigitalOcean => "DigitalOcean",
            Self::Vultr => "Vultr",
            Self::Linode => "Linode",
            Self::Bunny => "Bunny",
        })
    }
}

impl std::fmt::Display for UnservedReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NoZoneScopedToken => {
                "its API tokens cover a whole project and cannot be limited to one zone"
            }
            Self::NoModuleInImage => "the production Caddy image carries no DNS module for it",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cloudflare_is_served() {
        assert_eq!(
            DnsHost::Cloudflare.dns01_provider(),
            Ok(Dns01Provider::Cloudflare)
        );
    }

    #[test]
    fn hetzner_is_refused_for_want_of_a_zone_scoped_token() {
        assert_eq!(
            DnsHost::Hetzner.dns01_provider(),
            Err(UnservedReason::NoZoneScopedToken)
        );
    }

    #[test]
    fn hosts_without_a_module_are_refused_as_such() {
        for host in [
            DnsHost::DigitalOcean,
            DnsHost::Vultr,
            DnsHost::Linode,
            DnsHost::Bunny,
        ] {
            assert_eq!(
                host.dns01_provider(),
                Err(UnservedReason::NoModuleInImage),
                "{host:?}"
            );
        }
    }

    #[test]
    fn a_provider_serializes_as_its_caddy_module() {
        for provider in Dns01Provider::ALL {
            let value = serde_json::to_value(provider).unwrap();
            assert_eq!(value, provider.caddy_module(), "{provider:?}");
            assert_eq!(
                serde_json::from_value::<Dns01Provider>(value).unwrap(),
                *provider
            );
        }
    }

    #[test]
    fn a_token_file_is_named_by_its_caddy_module() {
        assert_eq!(
            Dns01Provider::Cloudflare.token_file_name(),
            "cloudflare.token"
        );
    }

    #[test]
    fn cloudflare_accepts_the_token_formats_its_module_accepts() {
        for token in [
            "a".repeat(35),
            format!("{}-_9Z", "a".repeat(46)),
            format!("cfut_{}", "b".repeat(32)),
            format!("cfat_{}", "c".repeat(256)),
        ] {
            assert!(Dns01Provider::Cloudflare.accepts_token(&token), "{token}");
        }
    }

    #[test]
    fn cloudflare_refuses_what_its_module_would_echo_back_in_an_error() {
        for token in [
            String::new(),
            "a".repeat(34),
            "a".repeat(51),
            format!("{} ", "a".repeat(40)),
            format!("{}\n", "a".repeat(40)),
            format!("{{{}}}", "a".repeat(40)),
            format!("\"{}\"", "a".repeat(40)),
            format!("{}é", "a".repeat(40)),
            format!("cfut_{}", "b".repeat(29)),
            format!("cfat_{}", "c".repeat(257)),
            format!("cfxt_{}", "d".repeat(51)),
        ] {
            assert!(
                !Dns01Provider::Cloudflare.accepts_token(&token),
                "{token:?}"
            );
        }
    }

    #[test]
    fn the_image_guards_the_module_of_every_served_provider() {
        let containerfile = include_str!("../../../../containers/caddy/Containerfile");
        for provider in Dns01Provider::ALL {
            let guard = format!(
                "caddy list-modules | grep -Fx dns.providers.{}",
                provider.caddy_module()
            );
            assert!(containerfile.contains(&guard), "{provider:?}");
        }
    }
}
