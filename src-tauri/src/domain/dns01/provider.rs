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

    /// The path of the file holding this provider's token for `zone`,
    /// relative to the DNS-01 directory of the production Caddy. A token is
    /// limited to the DNS of one zone, so each zone has its own file.
    pub fn token_path(self, zone: &str) -> String {
        format!("{}/{zone}.token", self.caddy_module())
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

/// A DNS-01 token deposited on a server: its provider and the zone its DNS
/// authority is limited to.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
pub struct Dns01Credential {
    pub provider: Dns01Provider,
    pub zone: String,
}

/// The longest zone whose `<zone>.token` fits a 255-byte file name.
const MAX_ZONE_LEN: usize = 255 - ".token".len();

/// `zone` as the derivation names it, lowercase and without the root dot, or
/// `None` when it is no DNS name of at least two labels. The result names a
/// file, so it carries only letters, digits, hyphens and dots, and leaves room
/// for the `.token` suffix within the file name limit.
pub fn normalize_zone(zone: &str) -> Option<String> {
    let zone = zone.strip_suffix('.').unwrap_or(zone).to_ascii_lowercase();
    let labels: Vec<&str> = zone.split('.').collect();
    let valid_label = |label: &&str| {
        (1..=63).contains(&label.len())
            && label
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            && !label.starts_with('-')
            && !label.ends_with('-')
    };
    (labels.len() >= 2 && zone.len() <= MAX_ZONE_LEN && labels.iter().all(valid_label))
        .then_some(zone)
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
    fn a_token_file_is_named_by_its_caddy_module_and_its_zone() {
        assert_eq!(
            Dns01Provider::Cloudflare.token_path("example.com"),
            "cloudflare/example.com.token"
        );
    }

    #[test]
    fn a_zone_is_normalized_as_the_derivation_names_it() {
        assert_eq!(
            normalize_zone("Example.COM.").as_deref(),
            Some("example.com")
        );
        assert_eq!(
            normalize_zone("xn--bcher-kva.example").as_deref(),
            Some("xn--bcher-kva.example")
        );
        assert_eq!(
            normalize_zone("eu.example.co.uk").as_deref(),
            Some("eu.example.co.uk")
        );
    }

    #[test]
    fn a_zone_that_is_no_dns_name_never_names_a_file() {
        for zone in [
            String::new(),
            "com".into(),
            ".".into(),
            "a..example.com".into(),
            "../example.com".into(),
            "example.com/..".into(),
            "a/b.example.com".into(),
            "-a.example.com".into(),
            "a-.example.com".into(),
            "exa mple.com".into(),
            "exämple.com".into(),
            format!("{}.com", "a".repeat(64)),
            format!("{}com", "a.".repeat(127)),
        ] {
            assert_eq!(normalize_zone(&zone), None, "{zone:?}");
        }
    }

    #[test]
    fn a_zone_names_a_token_file_within_the_file_name_limit() {
        // Four labels of 61 then one of n - 248, dots included: `zone(n)` is n bytes.
        let zone = |len: usize| {
            format!(
                "{}.{}",
                vec!["a".repeat(61); 4].join("."),
                "b".repeat(len - 248)
            )
        };
        assert_eq!(zone(249).len(), 249);
        let longest = normalize_zone(&zone(249)).expect("249 bytes fit");
        assert_eq!(
            Dns01Provider::Cloudflare
                .token_path(&longest)
                .rsplit('/')
                .next()
                .unwrap()
                .len(),
            255
        );
        assert_eq!(
            normalize_zone(&zone(250)),
            None,
            "250 bytes overflow NAME_MAX"
        );
    }

    #[test]
    fn a_credential_serializes_its_provider_and_zone() {
        let credential = Dns01Credential {
            provider: Dns01Provider::Cloudflare,
            zone: "example.com".into(),
        };
        let value = serde_json::to_value(&credential).unwrap();
        assert_eq!(
            value,
            serde_json::json!({"provider": "cloudflare", "zone": "example.com"})
        );
        assert_eq!(
            serde_json::from_value::<Dns01Credential>(value).unwrap(),
            credential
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
