use super::*;

pub(super) fn derive<'a>(
    get: impl Fn(&str) -> Option<&'a str>,
    dialect: Dialect,
    values: &HashMap<String, String>,
) -> Option<DerivedCache> {
    let messenger = messenger_redis_dsn(&get);
    // The Laravel stores that put Redis on the project's request path,
    // cache, queue, session and event broadcasting, the pre-11 *_DRIVER
    // spellings included; any of them saying `redis` means the pod needs
    // the cache member.
    let wants_cache = [
        "CACHE_STORE",
        "CACHE_DRIVER",
        "QUEUE_CONNECTION",
        "SESSION_DRIVER",
        "BROADCAST_CONNECTION",
        "BROADCAST_DRIVER",
    ]
    .iter()
    .any(|key| get(key) == Some("redis"))
        // Symfony wires Redis through URLs alone: REDIS_URL (cache,
        // sessions) or a redis Messenger transport DSN, the URL itself is
        // the request for the member.
        || get("REDIS_URL").is_some()
        || messenger.is_some();
    wants_cache.then(|| {
        // Same URL-over-split-keys merge for REDIS_URL; the Messenger DSN
        // fills in when REDIS_URL is absent, except its path (a stream
        // name, never a logical database) and its query (transport
        // configuration), both ignored.
        let redis_url = get("REDIS_URL").and_then(parse_connection_url);

        let from_messenger = redis_url.is_none();
        let identity = redis_url.or(messenger);
        let url = identity.as_ref();
        DerivedCache {
            port: url
                .and_then(|u| u.port)
                .unwrap_or_else(|| port_or(get("REDIS_PORT"), 6379)),
            username: url
                .and_then(|u| u.username.clone())
                .or_else(|| get("REDIS_USERNAME").map(str::to_string))
                .filter(|name| name != "default")
                .unwrap_or_default(),
            password: url
                .and_then(|u| u.password.clone())
                .or_else(|| get("REDIS_PASSWORD").map(str::to_string))
                .unwrap_or_default(),
            redis_database: url
                .filter(|_| !from_messenger)
                .and_then(|u| u.database.clone()),
            options: url
                .filter(|_| !from_messenger)
                .map(|u| u.options.clone())
                .unwrap_or_default(),
            port_key: match (url.and_then(|u| u.port), from_messenger) {
                (None, _) => PortKey::Split("REDIS_PORT"),
                (Some(_), false) => PortKey::Url("REDIS_URL"),
                (Some(_), true) => PortKey::MessengerDsn,
            },
            prefixes: match dialect {
                // Symfony names its cache pools and its Messenger streams
                // itself: nothing in the `.env` says which keys are the
                // project's, so none of them crosses (ADR 0025).
                Dialect::Symfony => CachePrefixes::Unknown,
                Dialect::Laravel => cache_prefixes::laravel(&|key| {
                    // A key the file does not name at all is what lets its
                    // default apply; one it names null or empty is a prefix
                    // Laravel leaves off the keys.
                    values.get(key)?;
                    Some(get(key).unwrap_or_default().to_string())
                }),
            },
        }
    })
}
/// Symfony Messenger's transport DSN when it targets Redis.
fn messenger_redis_dsn<'a>(get: &impl Fn(&str) -> Option<&'a str>) -> Option<ConnectionUrl> {
    get("MESSENGER_TRANSPORT_DSN")
        .and_then(parse_connection_url)
        .filter(|url| matches!(url.driver.as_str(), "redis" | "rediss"))
}
