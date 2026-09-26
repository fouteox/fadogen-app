//! Maps the nameservers of a zone to the DNS host that serves it.
//!
//! The names come from each host's documentation, read on 2026-09-26:
//! - Cloudflare: <https://developers.cloudflare.com/dns/nameservers/>
//! - Hetzner: <https://docs.hetzner.com/dns-console/dns/general/authoritative-name-servers/>
//! - DigitalOcean: <https://docs.digitalocean.com/products/networking/dns/getting-started/dns-registrars/>
//! - Vultr: <https://docs.vultr.com/products/network/dns/point-to-vultr-name-servers>
//! - Linode: <https://techdocs.akamai.com/cloud-computing/docs/configure-your-domains-authoritative-name-servers>
//! - Bunny: <https://bunny.net/docs/dns/nameservers>
//!
//! Nameservers a customer names on its own domain, which Cloudflare, Vultr,
//! Linode and Bunny all offer, match no pattern and read as unknown.

use super::provider::DnsHost;

/// The host a set of nameservers designates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NameserverHost {
    /// Every nameserver belongs to this recognized host.
    Host(DnsHost),
    /// No nameserver belongs to a recognized host.
    Unknown,
    /// The nameservers belong to several hosts, an unrecognized nameserver
    /// counting as a host of its own.
    Mixed,
}

/// Hosts that assign each zone nameservers under their own domains.
const HOSTED_SUFFIXES: &[(DnsHost, &[&str])] = &[(
    DnsHost::Cloudflare,
    &[
        "ns.cloudflare.com",
        "foundationdns.com",
        "foundationdns.net",
        "foundationdns.org",
    ],
)];

/// Hosts that serve every zone from a fixed list of nameservers. Hetzner's
/// list holds its primaries and the legacy names its documentation keeps.
const EXACT_NAMES: &[(DnsHost, &[&str])] = &[
    (
        DnsHost::Hetzner,
        &[
            "hydrogen.ns.hetzner.com",
            "oxygen.ns.hetzner.com",
            "helium.ns.hetzner.de",
            "ns1.first-ns.de",
            "robotns2.second-ns.de",
            "robotns3.second-ns.com",
            "ns1.your-server.de",
            "ns.second-ns.com",
            "ns3.second-ns.de",
        ],
    ),
    (
        DnsHost::DigitalOcean,
        &[
            "ns1.digitalocean.com",
            "ns2.digitalocean.com",
            "ns3.digitalocean.com",
        ],
    ),
    (DnsHost::Vultr, &["ns1.vultr.com", "ns2.vultr.com"]),
    (
        DnsHost::Linode,
        &[
            "ns1.linode.com",
            "ns2.linode.com",
            "ns3.linode.com",
            "ns4.linode.com",
            "ns5.linode.com",
        ],
    ),
    (DnsHost::Bunny, &["kiki.bunny.net", "coco.bunny.net"]),
];

/// The recognized host a nameserver belongs to, or `None`. The name is
/// compared case-insensitively, with or without its trailing dot.
fn host_of_nameserver(nameserver: &str) -> Option<DnsHost> {
    let name = nameserver.trim_end_matches('.').to_ascii_lowercase();
    let under_suffix = HOSTED_SUFFIXES.iter().find(|(_, suffixes)| {
        suffixes.iter().any(|suffix| {
            name.strip_suffix(suffix)
                .is_some_and(|rest| rest.ends_with('.'))
        })
    });
    under_suffix
        .or_else(|| {
            EXACT_NAMES
                .iter()
                .find(|(_, names)| names.contains(&name.as_str()))
        })
        .map(|(host, _)| *host)
}

/// The host the nameservers of a zone designate.
pub fn host_of_nameservers(nameservers: &[String]) -> NameserverHost {
    let hosts: Vec<Option<DnsHost>> = nameservers
        .iter()
        .map(|nameserver| host_of_nameserver(nameserver))
        .collect();
    match hosts.first() {
        Some(Some(host)) if hosts.iter().all(|other| *other == Some(*host)) => {
            NameserverHost::Host(*host)
        }
        _ if hosts.iter().all(Option::is_none) => NameserverHost::Unknown,
        _ => NameserverHost::Mixed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn cloudflare_standard_and_advanced_nameservers() {
        for ns in [
            "ada.ns.cloudflare.com",
            "bob.ns.cloudflare.com.",
            "blue.foundationdns.com",
            "blue.foundationdns.net",
            "blue.foundationdns.org.",
        ] {
            assert_eq!(host_of_nameserver(ns), Some(DnsHost::Cloudflare), "{ns}");
        }
    }

    #[test]
    fn hetzner_primaries_and_legacy_nameservers() {
        for ns in [
            "hydrogen.ns.hetzner.com",
            "oxygen.ns.hetzner.com",
            "helium.ns.hetzner.de",
            "ns1.first-ns.de",
            "robotns2.second-ns.de",
            "robotns3.second-ns.com",
            "ns1.your-server.de",
            "ns.second-ns.com",
            "ns3.second-ns.de",
        ] {
            assert_eq!(host_of_nameserver(ns), Some(DnsHost::Hetzner), "{ns}");
        }
    }

    #[test]
    fn hosts_named_by_exact_nameservers() {
        let cases: &[(&str, DnsHost)] = &[
            ("ns1.digitalocean.com", DnsHost::DigitalOcean),
            ("ns2.digitalocean.com", DnsHost::DigitalOcean),
            ("ns3.digitalocean.com", DnsHost::DigitalOcean),
            ("ns1.vultr.com", DnsHost::Vultr),
            ("ns2.vultr.com", DnsHost::Vultr),
            ("ns1.linode.com", DnsHost::Linode),
            ("ns2.linode.com", DnsHost::Linode),
            ("ns3.linode.com", DnsHost::Linode),
            ("ns4.linode.com", DnsHost::Linode),
            ("ns5.linode.com", DnsHost::Linode),
            ("kiki.bunny.net", DnsHost::Bunny),
            ("coco.bunny.net", DnsHost::Bunny),
        ];
        for (ns, host) in cases {
            assert_eq!(host_of_nameserver(ns), Some(*host), "{ns}");
        }
    }

    #[test]
    fn names_are_compared_case_insensitively() {
        assert_eq!(
            host_of_nameserver("ADA.NS.Cloudflare.COM."),
            Some(DnsHost::Cloudflare)
        );
        assert_eq!(
            host_of_nameserver("Hydrogen.NS.Hetzner.com"),
            Some(DnsHost::Hetzner)
        );
    }

    #[test]
    fn a_suffix_matches_only_at_a_label_boundary() {
        for ns in [
            "ns.cloudflare.com",
            "evilns.cloudflare.com",
            "ada.ns.cloudflare.com.example.net",
            "foundationdns.com",
            "xfoundationdns.net",
        ] {
            assert_eq!(host_of_nameserver(ns), None, "{ns}");
        }
    }

    #[test]
    fn exact_names_do_not_match_their_neighbours() {
        for ns in [
            "ns4.digitalocean.com",
            "ns3.vultr.com",
            "ns6.linode.com",
            "a.ns1.linode.com",
            "lili.bunny.net",
            "carbon.ns.hetzner.com",
        ] {
            assert_eq!(host_of_nameserver(ns), None, "{ns}");
        }
    }

    #[test]
    fn a_set_of_one_host_designates_it() {
        assert_eq!(
            host_of_nameservers(&names(&[
                "ada.ns.cloudflare.com.",
                "bob.ns.cloudflare.com."
            ])),
            NameserverHost::Host(DnsHost::Cloudflare)
        );
        assert_eq!(
            host_of_nameservers(&names(&[
                "hydrogen.ns.hetzner.com.",
                "oxygen.ns.hetzner.com.",
                "helium.ns.hetzner.de.",
            ])),
            NameserverHost::Host(DnsHost::Hetzner)
        );
        assert_eq!(
            host_of_nameservers(&names(&["kiki.bunny.net", "coco.bunny.net"])),
            NameserverHost::Host(DnsHost::Bunny)
        );
    }

    #[test]
    fn standard_and_advanced_cloudflare_nameservers_are_one_host() {
        assert_eq!(
            host_of_nameservers(&names(&["ada.ns.cloudflare.com", "blue.foundationdns.net"])),
            NameserverHost::Host(DnsHost::Cloudflare)
        );
    }

    #[test]
    fn a_set_of_unrecognized_nameservers_is_unknown() {
        assert_eq!(
            host_of_nameservers(&names(&["ns1.example.net", "ns2.example.net"])),
            NameserverHost::Unknown
        );
    }

    #[test]
    fn two_recognized_hosts_are_mixed() {
        assert_eq!(
            host_of_nameservers(&names(&["ada.ns.cloudflare.com", "ns1.digitalocean.com"])),
            NameserverHost::Mixed
        );
    }

    #[test]
    fn an_unrecognized_nameserver_beside_a_host_is_mixed() {
        assert_eq!(
            host_of_nameservers(&names(&["ada.ns.cloudflare.com", "ns1.example.net"])),
            NameserverHost::Mixed
        );
    }
}
