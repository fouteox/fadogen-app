//! The DNS-01 providers the production Caddy serves, and the DNS hosts
//! Fadogen recognizes from their nameservers.

/// A DNS-01 provider the production Caddy serves: its image carries the
/// `caddy-dns` module, and its API issues a token limited to the DNS of one
/// zone. Distinct from `IntegrationCapability::Dns`, which is the authority
/// of an integration's credential over zones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dns01Provider {
    Cloudflare,
}

impl Dns01Provider {
    pub const ALL: &'static [Self] = &[Self::Cloudflare];

    /// The module name in Caddy's `dns.providers` namespace.
    pub fn caddy_module(self) -> &'static str {
        match self {
            Self::Cloudflare => "cloudflare",
        }
    }
}

/// A DNS host recognized from the nameservers of a zone.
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
