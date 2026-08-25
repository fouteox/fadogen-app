//! Derivation of a project's stateful services from its `.env` file.
//!
//! The `Project` model stores no service list: the `.env` is the source of
//! truth the app itself reads, so the Container mode derives the pod members
//! from the same keys (`DB_CONNECTION`, `CACHE_STORE`, ...). Parsing follows
//! phpdotenv's immutable semantics — the first occurrence of a key wins —
//! since that is what the Laravel app will read.

use std::collections::HashMap;

use crate::domain::units::catalog::{DatabaseEngine, ProjectDatabase};

/// The stateful services a project's `.env` asks for. The cache engine is
/// not decided here: the `.env` only ever says `redis`, and the resolution
/// picks Redis or Valkey from the installed native flavour.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DerivedServices {
    pub database: Option<ProjectDatabase>,
    /// Port of the redis-protocol cache the `.env` points at, when any of
    /// the cache-bearing keys says `redis`.
    pub cache_port: Option<u16>,
}

/// Derives the stateful services from the text of a `.env` file.
pub fn derive_services(env: &str) -> DerivedServices {
    let values = parse_env(env);
    let get = |key: &str| values.get(key).map(String::as_str);

    let database = match get("DB_CONNECTION") {
        Some("mariadb") => Some(DatabaseEngine::MariaDb),
        Some("mysql") => Some(DatabaseEngine::MySql),
        Some("pgsql") => Some(DatabaseEngine::PostgreSql),
        // SQLite lives in the project tree (bind mounted as is), and an
        // engine Spin cannot containerize must not fabricate a member.
        _ => None,
    }
    .map(|engine| {
        let default_port = match engine {
            DatabaseEngine::MariaDb | DatabaseEngine::MySql => 3306,
            DatabaseEngine::PostgreSql => 5432,
        };
        // The fallbacks are Laravel's own config/database.php defaults: a
        // .env that omits a key still connects natively with them, so the
        // member must match them too.
        ProjectDatabase {
            engine,
            port: port_or(get("DB_PORT"), default_port),
            database: get("DB_DATABASE").unwrap_or("laravel").to_string(),
            username: get("DB_USERNAME").unwrap_or("root").to_string(),
            password: get("DB_PASSWORD").unwrap_or_default().to_string(),
        }
    });

    // The three Laravel stores that put Redis on the project's request path;
    // any of them saying `redis` means the pod needs the cache member.
    let wants_cache = ["CACHE_STORE", "QUEUE_CONNECTION", "SESSION_DRIVER"]
        .iter()
        .any(|key| get(key) == Some("redis"));
    let cache_port = wants_cache.then(|| port_or(get("REDIS_PORT"), 6379));

    DerivedServices {
        database,
        cache_port,
    }
}

fn port_or(value: Option<&str>, default: u16) -> u16 {
    value.and_then(|v| v.parse().ok()).unwrap_or(default)
}

/// Minimal dotenv parsing, matching how phpdotenv reads the same file:
/// `KEY=VALUE` lines, optional `export ` prefix, full-line `#` comments,
/// inline comments after whitespace on unquoted values, single or double
/// surrounding quotes stripped, and the first occurrence of a key winning
/// (immutable semantics).
fn parse_env(env: &str) -> HashMap<String, String> {
    let mut values = HashMap::new();
    for line in env.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line);
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty() {
            continue;
        }
        let value = value.trim();
        let value = if (value.starts_with('"') && value.ends_with('"') && value.len() >= 2)
            || (value.starts_with('\'') && value.ends_with('\'') && value.len() >= 2)
        {
            &value[1..value.len() - 1]
        } else {
            // Unquoted values end at an inline comment (whitespace + #).
            value
                .split_once(" #")
                .map_or(value, |(before, _)| before.trim_end())
        };
        values
            .entry(key.to_string())
            .or_insert_with(|| value.to_string());
    }
    values
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_spin_generated_mariadb_env_derives_the_database() {
        // The exact keys `build_env_values` writes for a MariaDB project.
        let env = "\
APP_URL=https://myapp.dev.localhost
DB_CONNECTION=mariadb
DB_HOST=127.0.0.1
DB_PORT=3306
DB_DATABASE=myapp
DB_USERNAME=root
DB_PASSWORD=
MAIL_MAILER=smtp
";
        let derived = derive_services(env);
        assert_eq!(
            derived.database,
            Some(ProjectDatabase {
                engine: DatabaseEngine::MariaDb,
                port: 3306,
                database: "myapp".into(),
                username: "root".into(),
                password: String::new(),
            })
        );
        assert_eq!(derived.cache_port, None);
    }

    #[test]
    fn every_engine_spelling_of_db_connection_maps_to_its_engine() {
        for (connection, engine) in [
            ("mariadb", DatabaseEngine::MariaDb),
            ("mysql", DatabaseEngine::MySql),
            ("pgsql", DatabaseEngine::PostgreSql),
        ] {
            let derived = derive_services(&format!("DB_CONNECTION={connection}\n"));
            assert_eq!(
                derived.database.expect(connection).engine,
                engine,
                "{connection}"
            );
        }
    }

    #[test]
    fn sqlite_and_unknown_connections_derive_no_database() {
        // SQLite lives in the project tree (bind mounted as is), and an
        // engine Spin cannot containerize must not fabricate a member.
        assert_eq!(derive_services("DB_CONNECTION=sqlite\n").database, None);
        assert_eq!(derive_services("DB_CONNECTION=sqlsrv\n").database, None);
        assert_eq!(derive_services("APP_NAME=x\n").database, None);
    }

    #[test]
    fn missing_db_keys_fall_back_to_the_laravel_defaults() {
        // Laravel's config/database.php defaults: database `laravel`, user
        // `root`, empty password, engine default port. A .env that omits
        // them still connects natively, so the member must match.
        let derived = derive_services("DB_CONNECTION=pgsql\n");
        let database = derived.database.expect("database derived");
        assert_eq!(database.port, 5432);
        assert_eq!(database.database, "laravel");
        assert_eq!(database.username, "root");
        assert_eq!(database.password, "");

        let derived = derive_services("DB_CONNECTION=mysql\n");
        assert_eq!(derived.database.expect("database derived").port, 3306);
    }

    #[test]
    fn an_unparseable_db_port_falls_back_to_the_engine_default() {
        let derived = derive_services("DB_CONNECTION=mariadb\nDB_PORT=null\n");
        assert_eq!(derived.database.expect("database derived").port, 3306);
    }

    #[test]
    fn any_redis_bearing_key_derives_the_cache() {
        for key in ["CACHE_STORE", "QUEUE_CONNECTION", "SESSION_DRIVER"] {
            let derived = derive_services(&format!("{key}=redis\n"));
            assert_eq!(derived.cache_port, Some(6379), "{key}");
        }
        let derived = derive_services("CACHE_STORE=redis\nREDIS_PORT=6380\n");
        assert_eq!(derived.cache_port, Some(6380));
    }

    #[test]
    fn non_redis_stores_derive_no_cache() {
        let env = "CACHE_STORE=database\nQUEUE_CONNECTION=database\nSESSION_DRIVER=file\n";
        assert_eq!(derive_services(env).cache_port, None);
    }

    #[test]
    fn quoted_values_are_unquoted_like_phpdotenv_reads_them() {
        let env = "DB_CONNECTION=\"mariadb\"\nDB_PASSWORD='p w'\nDB_DATABASE=\"my app\"\n";
        let database = derive_services(env).database.expect("database derived");
        assert_eq!(database.password, "p w");
        assert_eq!(database.database, "my app");
    }

    #[test]
    fn the_first_occurrence_of_a_key_wins() {
        // phpdotenv is immutable: a repeated key keeps its first value, so
        // the derivation must read the same one the app reads.
        let env = "DB_CONNECTION=mariadb\nDB_CONNECTION=pgsql\n";
        assert_eq!(
            derive_services(env).database.expect("database").engine,
            DatabaseEngine::MariaDb
        );
    }

    #[test]
    fn comments_export_prefixes_and_inline_comments_are_handled() {
        let env = "\
# database block
export DB_CONNECTION=mariadb
DB_DATABASE=myapp # the main schema
";
        let database = derive_services(env).database.expect("database derived");
        assert_eq!(database.engine, DatabaseEngine::MariaDb);
        assert_eq!(database.database, "myapp");
    }
}
