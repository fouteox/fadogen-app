use super::overrides::Overrides;
use super::*;
use crate::domain::services::mode::env_services::{
    Dialect, checked_env, is_loopback_host as local,
};
use crate::domain::services::reverb::model::{REVERB_APP_ID, REVERB_APP_KEY};
use base64::Engine;
use std::collections::HashMap;

type Settings = HashMap<String, String>;

fn setting<'a>(env: &'a Settings, key: &str) -> Option<&'a str> {
    env.get(key).map(|s| s.trim()).filter(|v| !v.is_empty())
}

fn valid_key(value: &str) -> bool {
    if value.contains("${") {
        return false;
    }
    let length = match value.strip_prefix("base64:") {
        Some(raw) => base64::engine::general_purpose::STANDARD
            .decode(raw)
            .map_or(0, |v| v.len()),
        None => value.len(),
    };
    length == 32
}

fn valid_port(value: &str) -> bool {
    value.parse::<u16>().is_ok_and(|n| n > 0)
}

fn port(env: &Settings, key: &str) -> bool {
    setting(env, key).is_none_or(valid_port)
}

const SQL: &[&str] = &[
    "mysql",
    "mysql2",
    "mariadb",
    "pgsql",
    "postgres",
    "postgresql",
    "sqlsrv",
];
const REDIS: &[&str] = &["redis", "rediss", "tcp", "tls"];

fn transport_option(key: &str) -> bool {
    matches!(
        key,
        "auto_setup"
            | "use_notify"
            | "check_delayed_interval"
            | "get_notify_timeout"
            | "redeliver_timeout"
            | "table_name"
            | "queue_name"
            | "dbindex"
            | "stream"
            | "group"
            | "consumer"
            | "delete_after_ack"
            | "delete_after_reject"
    )
}

mod messenger;

fn local_url(raw: &str, schemes: &[&str]) -> bool {
    url::Url::parse(raw).is_ok_and(|url| {
        schemes.contains(&url.scheme())
            && url.host_str().is_some_and(local)
            && url.port() != Some(0)
            && url.query_pairs().all(|(key, value)| match key.as_ref() {
                "host" => local(&value),
                "port" => valid_port(&value),
                key => {
                    matches!(
                        key,
                        "charset"
                            | "serverVersion"
                            | "sslmode"
                            | "ssl"
                            | "timeout"
                            | "prefix"
                            | "database"
                            | "db"
                            | "persistent"
                    ) || transport_option(key)
                }
            })
    })
}

fn valid_database(env: &Settings, root: &Path) -> bool {
    // A named queue connection overrides the application's default. An
    // unknown connection may use entirely different credentials and hosts.
    let driver = setting(env, "DB_QUEUE_CONNECTION")
        .filter(|value| !matches!(*value, "null" | "(null)"))
        .or_else(|| setting(env, "DB_CONNECTION"));
    if driver
        .is_some_and(|name| !matches!(name, "sqlite" | "mysql" | "mariadb" | "pgsql" | "sqlsrv"))
    {
        return false;
    }
    if let Some(raw) = setting(env, "DB_URL") {
        return local_url(raw, SQL) && setting(env, "DB_HOST").is_none_or(local);
    }
    // Older Laravel releases use DATABASE_URL. A local legacy URL cannot
    // vouch for a remote split configuration used by a newer release.
    if setting(env, "DATABASE_URL").is_some_and(|raw| !local_url(raw, SQL)) {
        return false;
    }
    let db = setting(env, "DB_DATABASE");
    match driver.unwrap_or("sqlite") {
        "sqlite" => root
            .join(db.unwrap_or("database/database.sqlite"))
            .is_file(),
        "mysql" | "mariadb" | "pgsql" | "sqlsrv" => {
            port(env, "DB_PORT")
                && setting(env, "DB_HOST").is_none_or(local)
                && db.is_some_and(|s| !s.contains('$'))
        }
        _ => false,
    }
}

fn queue(root: &Path, env: &Settings, result: &mut Detected, overrides: &Overrides) {
    let connection = env
        .get("QUEUE_CONNECTION")
        .or_else(|| env.get("QUEUE_DRIVER"));
    let Some(driver) = connection else { return };
    let driver = driver.trim().to_ascii_lowercase();
    let queue_key = match driver.as_str() {
        "redis" => "REDIS_QUEUE",
        "database" => "DB_QUEUE",
        "beanstalkd" => "BEANSTALKD_QUEUE",
        _ => "",
    };
    let queue_name = setting(env, queue_key).unwrap_or("default");
    if overrides.worker(&driver, queue_name) {
        return;
    }
    match driver.as_str() {
        "" | "null" | "(null)" | "sync" | "background" | "deferred" | "false" | "(false)" => return,
        "database" if !valid_database(env, root) => return result.issue(DatabaseConfig),
        "redis" => {
            if setting(env, "REDIS_QUEUE_CONNECTION")
                .is_some_and(|name| !matches!(name, "default" | "cache"))
                || !port(env, "REDIS_PORT")
                || setting(env, "REDIS_HOST").is_some_and(|host| !local(host))
                || setting(env, "REDIS_URL").is_some_and(|url| !local_url(url, REDIS))
            {
                return result.issue(RedisConfig);
            }
            if root.join("vendor/laravel/horizon/composer.json").is_file()
                && setting(env, "APP_ENV")
                    .is_some_and(|name| horizon::covers(root, name, queue_name))
            {
                if cfg!(windows) {
                    result.issue(MissingPcntl);
                } else {
                    return result.add("dev:horizon", ToolCommand::Php(&["artisan", "horizon"]));
                }
            }
        }
        "database" => {}
        "beanstalkd"
            if setting(env, "BEANSTALKD_QUEUE_HOST").is_none_or(local)
                && root.join("vendor/pda/pheanstalk/composer.json").is_file() => {}
        _ => return result.issue(QueueConfig),
    }
    result.add(
        "dev:queue",
        ToolCommand::Php(&["artisan", "queue:listen", "--tries=1", "--timeout=0"]),
    );
}

fn scheduler_script(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::String(command) => {
            let mut words = command.split_whitespace();
            matches!(words.next(), Some("php" | "@php"))
                && words.next() == Some("artisan")
                && words.next() == Some("schedule:work")
        }
        serde_json::Value::Array(commands) => commands.iter().any(scheduler_script),
        _ => false,
    }
}

fn schedule(root: &Path) -> Result<bool, DevelopmentIssue> {
    for path in [
        "routes/console.php",
        "app/Console/Kernel.php",
        "bootstrap/app.php",
    ] {
        if let Some(body) = text(&root.join(path))?
            && body.lines().any(|line| {
                let code = line.split("//").next().unwrap_or("").trim();
                !code.starts_with(['#', '*', '/'])
                    && (code.contains("Schedule::")
                        || code.contains("$schedule->")
                        || code.contains("->withSchedule("))
            })
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn reverb(root: &Path, env: &Settings, result: &mut Detected) {
    if setting(env, "BROADCAST_CONNECTION").or_else(|| setting(env, "BROADCAST_DRIVER"))
        != Some("reverb")
    {
        return;
    }
    // A managed proxy hostname or hosted endpoint already has a server.
    if setting(env, "REVERB_HOST").is_some_and(|v| !local(v))
        || (setting(env, "REVERB_APP_ID") == Some(REVERB_APP_ID)
            && setting(env, "REVERB_APP_KEY") == Some(REVERB_APP_KEY))
    {
        return;
    }
    if !root.join("vendor/laravel/reverb/composer.json").is_file()
        || [
            "REVERB_APP_ID",
            "REVERB_APP_KEY",
            "REVERB_APP_SECRET",
            "REVERB_HOST",
        ]
        .iter()
        .any(|k| setting(env, k).is_none_or(|v| v.contains('$')))
        || !port(env, "REVERB_PORT")
        || !port(env, "REVERB_SERVER_PORT")
        || setting(env, "REVERB_PORT").unwrap_or("443")
            != setting(env, "REVERB_SERVER_PORT").unwrap_or("8080")
    {
        result.issue(ReverbConfig);
    } else {
        result.add(
            "dev:reverb",
            ToolCommand::Php(&["artisan", "reverb:start", "--host=127.0.0.1"]),
        );
    }
}

pub(super) fn detect(
    root: &Path,
    url: &str,
    result: &mut Detected,
    overrides: &Overrides,
) -> Result<(), DevelopmentIssue> {
    let artisan = root.join("artisan").is_file();
    if !artisan && !root.join("bin/console").is_file() {
        return Ok(());
    }
    let Some(raw) = text(&root.join("composer.json"))? else {
        return Ok(());
    };
    let pkg: serde_json::Value = serde_json::from_str(&raw).map_err(|_| InvalidComposer)?;
    if !pkg.is_object() {
        return Err(InvalidComposer);
    }
    let requires = |package: &str| {
        pkg["require"][package].is_string() || pkg["require-dev"][package].is_string()
    };
    let laravel =
        artisan && (requires("laravel/framework") || root.join("bootstrap/app.php").is_file());
    if !laravel {
        // Flex recipes may require Messenger indirectly through a transport.
        let messenger = [
            "symfony/messenger",
            "symfony/doctrine-messenger",
            "symfony/redis-messenger",
            "symfony/amqp-messenger",
            "symfony/symfony",
        ]
        .into_iter()
        .any(requires)
            || root
                .join("vendor/symfony/messenger/composer.json")
                .is_file();
        if !root.join("bin/console").is_file() || !messenger {
            return Ok(());
        }
    }
    if !root.join("vendor/autoload.php").is_file() {
        result.issue(MissingVendor);
    }
    if !laravel {
        if result.summary.issues.contains(&MissingVendor) {
            return Ok(());
        }
        return messenger::detect(root, result);
    }
    if root.join("bootstrap/cache/config.php").is_file() {
        return Err(CachedConfig);
    }
    let raw = text(&root.join(".env"))?.ok_or(MissingEnv)?;
    let env = checked_env(
        &raw,
        Dialect::Laravel,
        &mut result.php_environment.references,
    )
    .ok_or(InvalidEnv)?;
    if let Some(cache) = setting(&env, "APP_CONFIG_CACHE")
        && (cache.contains('$') || root.join(cache).try_exists().map_err(|_| Unreadable)?)
    {
        return Err(CachedConfig);
    }
    if !matches!(
        setting(&env, "APP_ENV"),
        Some("local" | "dev" | "development")
    ) {
        return Err(UnsafeEnvironment);
    }
    if !setting(&env, "APP_KEY").is_some_and(valid_key) {
        return Err(MissingKey);
    }
    if setting(&env, "APP_URL").is_none_or(|v| v.trim_end_matches('/') != url.trim_end_matches('/'))
    {
        result.issue(UrlMismatch);
    }
    if result.summary.issues.contains(&MissingVendor) {
        return Ok(());
    }
    let overrides = overrides.with_composer(&pkg["scripts"]);
    queue(root, &env, result, &overrides);
    let managed_schedule = overrides
        .composer_scripts()
        .any(|key| key == "fadogen:schedule" || scheduler_script(&pkg["scripts"][key]));
    if !managed_schedule
        && (["fadogen:schedule", "dev", "schedule"]
            .iter()
            .any(|key| scheduler_script(&pkg["scripts"][*key]))
            || schedule(root)?)
    {
        result.add(
            "dev:scheduler",
            ToolCommand::Php(&["artisan", "schedule:work"]),
        );
    }
    if root.join("vendor/laravel/pail/composer.json").is_file() {
        if cfg!(windows) {
            result.issue(MissingPcntl);
        } else {
            result.add(
                "dev:pail",
                ToolCommand::Php(&["artisan", "pail", "--timeout=0"]),
            );
        }
    }
    reverb(root, &env, result);
    if root
        .join("vendor/inertiajs/inertia-laravel/composer.json")
        .is_file()
        && ["bootstrap/ssr/ssr.js", "bootstrap/ssr/ssr.mjs"]
            .iter()
            .any(|file| root.join(file).is_file())
    {
        result.add(
            "dev:ssr",
            ToolCommand::Php(&["artisan", "inertia:start-ssr"]),
        );
    }
    result.launches.retain(|launch| !overrides.replaces(launch));
    Ok(())
}
