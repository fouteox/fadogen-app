use super::*;

pub(super) fn derive<'a>(
    get: impl Fn(&str) -> Option<&'a str>,
    dialect: Dialect,
) -> Option<DerivedDatabase> {
    // Laravel's ConfigurationUrlParser: a DB_URL's driver, port, database
    // and credentials override the split keys, and the components it omits
    // keep falling back to them (the merge filters nulls). DATABASE_URL is
    // the fallback spelling: Doctrine's standard for Symfony projects, and
    // what Laravel 10 and earlier read (their config used
    // env('DATABASE_URL')), approximated through the same parser.
    // Only a URL that names a database engine may claim the derivation: a
    // syntactically valid but unrelated DB_URL (an HTTP service, say) must
    // fall through to Doctrine's DATABASE_URL, while a deliberate sqlite://
    // is terminal (no member, no fallback).
    let db_url = [
        ("DB_URL", get("DB_URL")),
        ("DATABASE_URL", get("DATABASE_URL")),
    ]
    .into_iter()
    .filter_map(|(key, value)| Some((key, parse_connection_url(value?)?)))
    .find(|(_, url)| {
        database_engine_from_url(url).is_some()
                // Database drivers Fadogen cannot containerize are terminal:
                // the app deliberately talks to that engine, falling back
                // to another key would derive the wrong member.
                || matches!(
                    url.driver.as_str(),
                    "sqlite" | "sqlite3" | "sqlsrv" | "mssql"
                )
    });
    let db_url_key = db_url.as_ref().map(|(key, _)| *key);
    let db_url = db_url.map(|(_, url)| url);
    let engine = match &db_url {
        Some(url) => database_engine_from_url(url),
        None => match get("DB_CONNECTION") {
            Some("mariadb") => Some(DatabaseEngine::MariaDb),
            Some("mysql") => Some(DatabaseEngine::MySql),
            Some("pgsql") => Some(DatabaseEngine::PostgreSql),
            // SQLite lives in the project tree (bind mounted as is), and an
            // engine Fadogen cannot containerize must not fabricate a member.
            _ => None,
        },
    };
    engine.map(|engine| {
        let default_port = match engine {
            DatabaseEngine::MariaDb | DatabaseEngine::MySql => 3306,
            DatabaseEngine::PostgreSql => 5432,
        };
        let url = db_url.as_ref();
        // The remaining fallbacks are Laravel's own config/database.php
        // defaults: a .env that omits a key still connects natively with
        // them, so the member must match them too.
        DerivedDatabase {
            engine,
            port: url
                .and_then(|u| u.port)
                .unwrap_or_else(|| port_or(get("DB_PORT"), default_port)),
            // Whichever key actually spells the port out: a URL without one
            // falls through to DB_PORT, which is then what a plan rewrites.
            port_key: match (url.and_then(|u| u.port), db_url_key) {
                (Some(_), Some(key)) => PortKey::Url(key),
                _ => PortKey::Split("DB_PORT"),
            },
            database: url
                .and_then(|u| u.database.clone())
                .or_else(|| get("DB_DATABASE").map(str::to_string))
                .unwrap_or_else(|| "laravel".to_string()),
            username: url
                .and_then(|u| u.username.clone())
                .or_else(|| get("DB_USERNAME").map(str::to_string))
                .unwrap_or_else(|| "root".to_string()),
            password: url
                .and_then(|u| u.password.clone())
                .or_else(|| get("DB_PASSWORD").map(str::to_string))
                .unwrap_or_default(),
            options: url.map(|u| u.options.clone()).unwrap_or_default(),
            // The effective driver spelling: a ?driver= override wins over
            // the raw scheme, exactly what the reader will re-resolve.
            url_scheme: url.map(|u| u.driver.clone()),
            foreign_url: url.is_some_and(|u| !reaches_the_member(u, engine)),
            schema_connection: match dialect {
                Dialect::Laravel => get("DB_CONNECTION").map(str::to_string),
                Dialect::Symfony => None,
            },
        }
    })
}
/// The container engine a connection URL names, through the parser's driver
/// aliases (mysql2 is the RDS spelling). Doctrine spells MariaDB as mysql://
/// plus a serverVersion option naming mariadb (either spelling,
/// mariadb-11.8 or 10.11.2-MariaDB): the member must run MariaDB or
/// migrations diverge from what the preserved option makes Doctrine
/// generate.
fn database_engine_from_url(url: &ConnectionUrl) -> Option<DatabaseEngine> {
    match url.driver.as_str() {
        "mysql" | "mysql2" => {
            let mariadb = url.options.iter().any(|(key, value)| {
                key == "serverVersion" && value.to_ascii_lowercase().contains("mariadb")
            });
            Some(if mariadb {
                DatabaseEngine::MariaDb
            } else {
                DatabaseEngine::MySql
            })
        }
        "mariadb" => Some(DatabaseEngine::MariaDb),
        "pgsql" | "postgres" | "postgresql" => Some(DatabaseEngine::PostgreSql),
        _ => None,
    }
}

/// Whether a client that connects through `url` as the `.env` writes it, run
/// in the pod, reaches the database member: it listens on the IPv4 loopback
/// alone. A client of the mysql family reads `localhost` as its own Unix
/// socket, which lives in another container; libpq resolves it.
fn reaches_the_member(url: &ConnectionUrl, engine: DatabaseEngine) -> bool {
    !url.unix_socket
        && match url.host.as_deref() {
            Some("127.0.0.1") => true,
            Some(host) => {
                engine == DatabaseEngine::PostgreSql && host.eq_ignore_ascii_case("localhost")
            }
            None => false,
        }
}
