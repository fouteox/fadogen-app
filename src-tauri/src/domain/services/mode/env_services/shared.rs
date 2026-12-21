use super::*;

pub(super) fn derive<'a>(get: impl Fn(&str) -> Option<&'a str>) -> DerivedShared {
    // Scout only talks to Typesense when it is the driver, and only a
    // loopback host is the machine's own server: a project indexing on a
    // remote Typesense is reached from the pod as it is.
    let typesense = get("SCOUT_DRIVER") == Some("typesense")
        && get("TYPESENSE_HOST").is_some_and(is_loopback_host);
    // An endpoint is the only thing that tells a local S3 from a remote
    // one: a project storing on a real S3 carries one too, and the pod
    // reaches that one exactly as the .env writes it.
    let s3_endpoint = get("AWS_ENDPOINT").and_then(loopback_endpoint);
    DerivedShared {
        typesense,
        // 8108 is the default of Scout's published `config/scout.php`.
        typesense_port: typesense.then(|| port_or(get("TYPESENSE_PORT"), 8108)),
        s3_bucket: s3_endpoint
            .as_ref()
            .and_then(|_| get("AWS_BUCKET"))
            .filter(|bucket| !bucket.is_empty())
            .map(str::to_string),
        typesense_managed: get("TYPESENSE_API_KEY")
            == Some(crate::domain::services::typesense::model::TYPESENSE_API_KEY),
        s3_managed: get("AWS_ACCESS_KEY_ID")
            == Some(crate::domain::services::garage::model::GARAGE_ACCESS_KEY_ID),
        s3_endpoint,
        // The name is composed the way the Caddyfile mounts its block and
        // the generation writes the `.env`, never spelled out here: the
        // three sides drifting apart is what issue #157 was.
        reverb: get("REVERB_HOST").and_then(|host| {
            if host == caddy::shared_service_host(REVERB_PROXY_SUBDOMAIN) {
                Some(DerivedReverb::ProxyHost)
            } else if is_loopback_host(host) {
                // Laravel's own config/broadcasting.php defaults for the
                // client side, so the pinned member reads what the app
                // would have read.
                Some(DerivedReverb::Loopback(SharedReverb {
                    port: port_or(get("REVERB_PORT"), 443),
                    scheme: get("REVERB_SCHEME").unwrap_or("https").to_string(),
                }))
            } else {
                None
            }
        }),
    }
}
/// A URL the `.env` points at the host loopback, split for the pod to
/// re-address on the gateway. `None` for anything else: another host is
/// reached from the pod as it is, and a malformed URL is left alone rather
/// than pinned to a guess.
fn loopback_endpoint(raw: &str) -> Option<SharedEndpoint> {
    let (scheme, rest) = raw.trim().split_once("://")?;
    let (authority, path) = match rest.find('/') {
        Some(start) => (&rest[..start], &rest[start..]),
        None => (rest, ""),
    };
    let (host, port) = split_host_port(authority)?;
    is_loopback_host(host).then(|| SharedEndpoint {
        scheme: scheme.to_ascii_lowercase(),
        port,
        path: path.to_string(),
    })
}

/// The host and port of a URL authority, the bracketed IPv6 form included.
/// `None` when a port is present but unreadable: dropping it would silently
/// re-address the pod to the scheme's default port.
fn split_host_port(authority: &str) -> Option<(&str, Option<u16>)> {
    if authority.starts_with('[')
        && let Some(close) = authority.find(']')
    {
        let (host, rest) = authority.split_at(close + 1);
        return match rest.strip_prefix(':') {
            Some(port) => Some((host, Some(port.parse().ok()?))),
            None => rest.is_empty().then_some((host, None)),
        };
    }
    match authority.rsplit_once(':') {
        Some((host, port)) => Some((host, Some(port.parse().ok()?))),
        None => Some((authority, None)),
    }
}

/// Whether a host names the machine's own loopback, the addresses the host
/// gateway takes over inside a pod (ADR 0025): a pod's own loopback is the
/// pod, never the host.
pub(crate) fn is_loopback_host(host: &str) -> bool {
    let host = host.trim();
    // An IPv6 literal travels bracketed in a URL authority.
    let host = host
        .strip_prefix('[')
        .and_then(|inner| inner.strip_suffix(']'))
        .unwrap_or(host);
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}
