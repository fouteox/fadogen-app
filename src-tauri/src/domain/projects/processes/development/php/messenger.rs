use super::*;
use yaml_rust2::Yaml;

// Flex moved Messenger out of the framework section in Symfony 8.2.
// A second definition can change the DSN or its options.
fn async_transport(config: &Yaml) -> Result<Option<&Yaml>, DevelopmentIssue> {
    let nested = &config["framework"]["messenger"]["transports"]["async"];
    let standalone = &config["messenger"]["transports"]["async"];
    match (nested.is_badvalue(), standalone.is_badvalue()) {
        (true, true) => Ok(None),
        (false, true) => Ok(Some(nested)),
        (true, false) => Ok(Some(standalone)),
        (false, false) => Err(QueueConfig),
    }
}

pub(super) fn detect(root: &Path, result: &mut Detected) -> Result<(), DevelopmentIssue> {
    let Some(config) = text(&root.join("config/packages/messenger.yaml"))? else {
        return Ok(());
    };
    // Alias expansion can be much larger than the input on disk.
    use yaml_rust2::scanner::{Scanner, TokenType};
    if Scanner::new(config.chars()).any(|token| matches!(token.1, TokenType::Alias(_))) {
        return Err(QueueConfig);
    }
    let docs = yaml_rust2::YamlLoader::load_from_str(&config).map_err(|_| QueueConfig)?;
    let [doc] = docs.as_slice() else {
        return Err(QueueConfig);
    };
    let Some(transport) = async_transport(doc)? else {
        return Ok(());
    };
    if async_transport(&doc["when@dev"])?.is_some()
        || !doc["when@dev"]["imports"].is_badvalue()
        || !doc["imports"].is_badvalue()
        || root.join("config/packages/dev/messenger.yaml").is_file()
    {
        return Err(QueueConfig);
    }
    // Transport options override the host in the DSN. Only accept options
    // whose meaning cannot redirect the consumer to another server.
    let options = &transport["options"];
    if !(options.is_badvalue()
        || options.as_hash().is_some_and(|map| {
            map.keys()
                .all(|key| key.as_str().is_some_and(transport_option))
        }))
    {
        return Err(QueueConfig);
    }
    let source = transport
        .as_str()
        .or_else(|| transport["dsn"].as_str())
        .ok_or(QueueConfig)?;
    if root.join(".env.local.php").is_file() {
        return Err(CachedConfig);
    }
    let mut raw = text(&root.join(".env"))?.ok_or(MissingEnv)?;
    for name in [".env.local", ".env.dev", ".env.dev.local"] {
        // Symfony selects the environment before reading its specific files.
        if name == ".env.dev" {
            let base = checked_env(
                &raw,
                Dialect::Symfony,
                &mut result.php_environment.references,
            )
            .ok_or(InvalidEnv)?;
            if setting(&base, "APP_ENV") != Some("dev") {
                return Err(UnsafeEnvironment);
            }
        }
        if let Some(extra) = text(&root.join(name))? {
            raw.push('\n');
            raw.push_str(&extra);
        }
    }
    let env = checked_env(
        &raw,
        Dialect::Symfony,
        &mut result.php_environment.references,
    )
    .ok_or(InvalidEnv)?;
    if setting(&env, "APP_ENV") != Some("dev") {
        return Err(UnsafeEnvironment);
    }
    let dsn = if let Some(key) = source
        .strip_prefix("%env(")
        .and_then(|v| v.strip_suffix(")%"))
    {
        let value = setting(&env, key).ok_or(QueueConfig)?;
        result.php_environment.references.insert(key.to_owned());
        value
    } else {
        source
    };
    if dsn.starts_with("sync://") || dsn.starts_with("in-memory://") {
        return Ok(());
    }
    let doctrine = dsn.split('?').next() == Some("doctrine://default")
        && url::Url::parse(dsn)
            .is_ok_and(|url| url.query_pairs().all(|(k, _)| transport_option(&k)))
        && setting(&env, "DATABASE_URL")
            .is_some_and(|db| db.starts_with("sqlite:") || local_url(db, SQL));
    if !(doctrine || local_url(dsn, &["amqp", "amqps", "redis", "rediss"])) {
        return Err(QueueConfig);
    }
    result.add(
        "dev:messenger",
        ToolCommand::Php(&["bin/console", "messenger:consume", "async"]),
    );
    Ok(())
}
