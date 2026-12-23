/// A connection URL as Laravel's ConfigurationUrlParser reads it (PHP's
/// `parse_url` then `rawurldecode` on every component). Components the URL
/// omits stay `None`, so the split `DB_*`/`REDIS_*` keys keep filling them,
/// exactly the parser's null-filtered merge.
pub(super) struct ConnectionUrl {
    /// Query `driver` when present, the URL scheme otherwise: the query is
    /// merged last by the parser, so it outranks the component. Also the
    /// spelling the rebuilt pinned URL carries, what the reader will
    /// re-resolve (Doctrine has no mariadb:// scheme, its MariaDB stays
    /// mysql:// plus serverVersion).
    pub(super) driver: String,
    pub(super) username: Option<String>,
    pub(super) password: Option<String>,
    /// The host the client connects to, query `host` first like every other
    /// component, `None` for a URL that names none.
    pub(super) host: Option<String>,
    /// Whether the query names a Unix socket, which outranks the host.
    pub(super) unix_socket: bool,
    pub(super) port: Option<u16>,
    pub(super) database: Option<String>,
    /// Query options beyond the identity keys, in document order (a
    /// repeated key keeps its last value, like parse_str). Laravel applies
    /// them to the connection, so the normalization must carry them.
    pub(super) options: Vec<(String, String)>,
}

pub(super) fn parse_connection_url(raw: &str) -> Option<ConnectionUrl> {
    let (scheme, rest) = raw.split_once("://")?;
    let rest = rest.split('#').next().unwrap_or(rest);
    let (rest, query) = match rest.split_once('?') {
        Some((rest, query)) => (rest, Some(query)),
        None => (rest, None),
    };
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i + 1..]),
        None => (rest, ""),
    };
    let (userinfo, hostport) = match authority.rsplit_once('@') {
        Some((userinfo, hostport)) => (Some(userinfo), hostport),
        None => (None, authority),
    };
    // A present-but-empty user (redis://:secret@h) is the default user and
    // must override a split username on the merge, exactly parse_url's
    // present empty component, only an absent userinfo yields None.
    let (username, password) = match userinfo {
        None => (None, None),
        Some(info) => match info.split_once(':') {
            Some((user, password)) => (Some(percent_decode(user)), Some(percent_decode(password))),
            None => (Some(percent_decode(info)), None),
        },
    };
    // The port follows the last colon of the authority, outside IPv6
    // brackets.
    let (host, port_text) = match hostport.rfind(']') {
        Some(end) => (&hostport[..=end], hostport[end + 1..].strip_prefix(':')),
        None => match hostport.rsplit_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (hostport, None),
        },
    };
    let database = path.split('/').next().filter(|s| !s.is_empty());
    // ConfigurationUrlParser merges the query string (parse_str) LAST,
    // array_merge($config, primary, query), so a query option outranks
    // the URL component it duplicates, and both outrank the split keys.
    let mut query_pairs: Vec<(String, String)> = Vec::new();
    for pair in query
        .unwrap_or_default()
        .split('&')
        .filter(|p| !p.is_empty())
    {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        let (key, value) = (query_decode(key), query_decode(value));
        match query_pairs
            .iter_mut()
            .find(|(existing, _)| *existing == key)
        {
            Some(entry) => entry.1 = value,
            None => query_pairs.push((key, value)),
        }
    }
    let take = |key: &str| {
        query_pairs
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
    };
    // Identity keys are absorbed into the derived fields; the topology
    // keys are consumed too, preserved, a residual ?host= or ?unix_socket=
    // would override the rebuilt loopback URL on Laravel's query-last
    // merge.
    const CONSUMED_KEYS: [&str; 7] = [
        "driver",
        "host",
        "port",
        "username",
        "password",
        "database",
        "unix_socket",
    ];
    let options: Vec<(String, String)> = query_pairs
        .iter()
        .filter(|(key, _)| !CONSUMED_KEYS.contains(&key.as_str()))
        .cloned()
        .collect();
    Some(ConnectionUrl {
        driver: take("driver").unwrap_or_else(|| scheme.to_ascii_lowercase()),
        username: take("username").or(username),
        password: take("password").or(password),
        host: take("host").or_else(|| (!host.is_empty()).then(|| percent_decode(host))),
        unix_socket: take("unix_socket").is_some_and(|socket| !socket.is_empty()),
        port: take("port")
            .and_then(|p| p.parse().ok())
            .or_else(|| port_text.and_then(|p| p.parse().ok())),
        database: take("database").or_else(|| database.map(percent_decode)),
        options,
    })
}

/// `parse_str`: in a query string `+` reads as a space, then `%XX` decodes.
fn query_decode(component: &str) -> String {
    percent_decode(&component.replace('+', " "))
}

/// `rawurldecode`: every `%XX` becomes its byte, everything else passes
/// through (an invalid sequence stays literal, like PHP).
fn percent_decode(component: &str) -> String {
    let bytes = component.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let (Some(high), Some(low)) = (
                bytes.get(i + 1).and_then(|b| (*b as char).to_digit(16)),
                bytes.get(i + 2).and_then(|b| (*b as char).to_digit(16)),
            )
        {
            out.push((high * 16 + low) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}
