use crate::domain::projects::generation::env_editor::update_env_file;
use crate::domain::projects::generation::model::{
    CreateLaravelProjectRequest, CreateSymfonyProjectRequest, Database, QueueBackend, QueueService,
};
use crate::domain::projects::generation::pipeline::EnvServicePorts;
use crate::domain::services::caddy;
use crate::domain::units::catalog::{self, DatabaseEngine};
use std::path::Path;

type Result<T> = crate::domain::projects::error::Result<T>;

/// The project's slug: the first hostname label of its resolved `APP_URL`,
/// which `ProjectService::unique_local_url` has already sanitized and
/// deduplicated.
pub fn project_slug(app_url: &str) -> String {
    let host = app_url.split("://").nth(1).unwrap_or(app_url);
    let label = host.split(['.', ':', '/']).next().unwrap_or(host);
    caddy::sanitize_hostname(label)
}

/// Derives the project's database name from its resolved `APP_URL`.
///
/// Hyphens become underscores so the result stays a bare identifier on
/// MariaDB, MySQL and PostgreSQL. The container pod bootstraps its database
/// from `DB_DATABASE` in the `.env`, so this single derivation covers both
/// modes.
pub fn database_name(app_url: &str) -> String {
    project_slug(app_url).replace('-', "_")
}

pub(crate) fn laravel_database(database: Database) -> (&'static str, Option<u16>) {
    match database {
        Database::Sqlite => ("sqlite", None),
        Database::Mysql => ("mysql", Some(3306u16)),
        Database::Mariadb => ("mariadb", Some(3306)),
        Database::Postgresql => ("pgsql", Some(5432)),
    }
}

/// Builds the env values for the project based on the request and resolved service ports.
///
/// `app_url` is the project's resolved `local_url` (sanitized + deduplicated
/// hostname). It is the single source of truth for the served domain, so it must
/// be passed in rather than rebuilt from `project_name`, which is unsanitized and
/// not deduplicated (a reserved/duplicate name would otherwise yield a wrong URL).
pub fn build_env_values(
    request: &CreateLaravelProjectRequest,
    ports: &EnvServicePorts,
    app_url: &str,
) -> Vec<(&'static str, String)> {
    let mut values: Vec<(&str, String)> = Vec::new();

    // App URL
    values.push(("APP_URL", app_url.to_string()));

    // Database configuration
    let (connection, default_port) = laravel_database(request.database);
    values.push(("DB_CONNECTION", connection.into()));

    if let Some(default_port) = default_port {
        let port = ports.db_port.unwrap_or(default_port);
        values.push(("DB_HOST", "127.0.0.1".into()));
        values.push(("DB_PORT", port.to_string()));
        values.push(("DB_DATABASE", database_name(app_url)));
        values.push(("DB_USERNAME", "root".into()));
        values.push(("DB_PASSWORD", String::new()));
    }

    // Cache/Queue config when queue is enabled
    if request.queue_service != QueueService::None {
        match request.queue_backend {
            QueueBackend::Redis | QueueBackend::Valkey => {
                let redis_port = ports.redis_port.unwrap_or(6379);
                values.push(("CACHE_STORE", "redis".into()));
                values.push(("QUEUE_CONNECTION", "redis".into()));
                values.push(("SESSION_DRIVER", "redis".into()));
                values.push(("REDIS_HOST", "127.0.0.1".into()));
                values.push(("REDIS_PORT", redis_port.to_string()));
                // Every project shares the instance: the connection prefix
                // is what isolates its keys, cache ones included, and Laravel
                // derives it from APP_NAME, which two projects may share.
                // The slug they cannot.
                let slug = project_slug(app_url);
                values.push(("REDIS_PREFIX", format!("{slug}-database-")));
                if request.queue_service == QueueService::Horizon {
                    values.push(("HORIZON_PREFIX", format!("{slug}-horizon:")));
                }
            }
            QueueBackend::Database => {
                values.push(("QUEUE_CONNECTION", "database".into()));
            }
        }
    }

    // Mailpit SMTP
    values.push(("MAIL_MAILER", "smtp".into()));
    values.push(("MAIL_HOST", "127.0.0.1".into()));
    values.push(("MAIL_PORT", "1025".into()));

    values
}

/// Configures Doctrine and the shared Mailpit service for Symfony.
pub fn build_symfony_env_values(
    request: &CreateSymfonyProjectRequest,
    ports: &EnvServicePorts,
    app_url: &str,
) -> Vec<(&'static str, String)> {
    vec![
        (
            "DATABASE_URL",
            symfony_database_url(request.database, ports, app_url),
        ),
        ("MAILER_DSN", "smtp://127.0.0.1:1025".into()),
        // The address of the links a command or a worker builds, outside any
        // request.
        ("DEFAULT_URI", app_url.to_owned()),
    ]
}

/// The Doctrine connection URL, in the doctrine-bundle recipe's own format
/// (quoted value, `serverVersion` + `charset` options, the recipe marks
/// `serverVersion` as mandatory). MariaDB has no scheme of its own in
/// Doctrine: it is spelled `mysql://` plus a `serverVersion` naming mariadb,
/// which is also the marker the container derivation keys the engine on.
///
/// `serverVersion` comes from the installed native service; when none exists
/// (Container mode installs nothing natively), it falls back to the image
/// pinned for the highest major, which is exactly what the pod member of a
/// project with no native instance will run (ADR 0025).
fn symfony_database_url(database: Database, ports: &EnvServicePorts, app_url: &str) -> String {
    let (scheme, default_port, engine, version_suffix, charset) = match database {
        Database::Sqlite => {
            return "\"sqlite:///%kernel.project_dir%/var/data_%kernel.environment%.db\"".into();
        }
        Database::Mysql => ("mysql", 3306u16, DatabaseEngine::MySql, "", "utf8mb4"),
        Database::Mariadb => (
            "mysql",
            3306,
            DatabaseEngine::MariaDb,
            "-MariaDB",
            "utf8mb4",
        ),
        Database::Postgresql => ("postgresql", 5432, DatabaseEngine::PostgreSql, "", "utf8"),
    };
    let port = ports.db_port.unwrap_or(default_port);
    let server_version = ports
        .db_server_version
        .as_deref()
        .unwrap_or_else(|| catalog::latest_database_tag(engine));
    format!(
        "\"{scheme}://root@127.0.0.1:{port}/{database}?serverVersion={server_version}{version_suffix}&charset={charset}\"",
        database = database_name(app_url),
    )
}

pub async fn configure_symfony_env(
    request: &CreateSymfonyProjectRequest,
    ports: &EnvServicePorts,
    project_path: &Path,
    app_url: &str,
) -> Result<()> {
    let values = build_symfony_env_values(request, ports, app_url);
    let refs: Vec<(&str, &str)> = values.iter().map(|(k, v)| (*k, v.as_str())).collect();
    update_env_file(&project_path.join(".env"), &refs).await?;
    Ok(())
}

pub async fn configure_env(
    request: &CreateLaravelProjectRequest,
    ports: &EnvServicePorts,
    project_path: &Path,
    app_url: &str,
) -> Result<()> {
    let values = build_env_values(request, ports, app_url);
    let refs: Vec<(&str, &str)> = values.iter().map(|(k, v)| (*k, v.as_str())).collect();

    // Create database.sqlite if needed
    if request.database == Database::Sqlite {
        let db_path = project_path.join("database").join("database.sqlite");
        if !db_path.exists() {
            if let Some(parent) = db_path.parent()
                && let Err(e) = tokio::fs::create_dir_all(parent).await
            {
                log::warn!("Failed to create database directory: {e}");
            }
            if let Err(e) = tokio::fs::write(&db_path, "").await {
                log::warn!("Failed to create database.sqlite: {e}");
            }
        }
    }

    update_env_file(&project_path.join(".env"), &refs).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::projects::generation::model::*;
    use crate::domain::projects::generation::steps::packages::env_value;

    const TEST_APP_URL: &str = "https://myapp.dev.localhost";

    fn base_request() -> CreateLaravelProjectRequest {
        CreateLaravelProjectRequest {
            directory: "dir".into(),
            project_name: "myapp".into(),
            php_version: "8.4".into(),
            mode: crate::domain::projects::DevMode::Native,
            database: Database::Sqlite,
            starter_kit: StarterKit::None,
            custom_starter_kit_repo: String::new(),
            authentication: Authentication::Native,
            volt: false,
            testing_framework: TestingFramework::Pest,
            js_package_manager: JsPackageManager::Bun,
            queue_service: QueueService::None,
            queue_backend: QueueBackend::Redis,
            task_scheduler: false,
            reverb: false,
            octane: false,
            scout: false,
            s3_storage: false,
            outdated_datastore_choices: OutdatedDatastoreChoices::default(),
        }
    }

    fn default_ports() -> EnvServicePorts {
        EnvServicePorts {
            db_port: None,
            db_server_version: None,
            redis_port: None,
            typesense_port: None,
            garage_s3_port: None,
            garage_in_pod: false,
        }
    }

    #[test]
    fn test_build_env_values_sqlite() {
        let request = base_request();
        let values = build_env_values(&request, &default_ports(), TEST_APP_URL);
        assert!(
            values
                .iter()
                .any(|(k, v)| *k == "DB_CONNECTION" && v == "sqlite")
        );
        assert!(!values.iter().any(|(k, _)| *k == "DB_HOST"));
    }

    #[test]
    fn test_build_env_values_mysql_default_port() {
        let mut request = base_request();
        request.database = Database::Mysql;
        let values = build_env_values(&request, &default_ports(), TEST_APP_URL);
        assert!(
            values
                .iter()
                .any(|(k, v)| *k == "DB_CONNECTION" && v == "mysql")
        );
        assert!(values.iter().any(|(k, v)| *k == "DB_PORT" && v == "3306"));
    }

    #[test]
    fn test_build_env_values_mysql_custom_port() {
        let mut request = base_request();
        request.database = Database::Mysql;
        let ports = EnvServicePorts {
            db_port: Some(3307),
            ..default_ports()
        };
        let values = build_env_values(&request, &ports, TEST_APP_URL);
        assert!(values.iter().any(|(k, v)| *k == "DB_PORT" && v == "3307"));
    }

    #[test]
    fn test_build_env_values_postgresql() {
        let mut request = base_request();
        request.database = Database::Postgresql;
        let values = build_env_values(&request, &default_ports(), TEST_APP_URL);
        assert!(
            values
                .iter()
                .any(|(k, v)| *k == "DB_CONNECTION" && v == "pgsql")
        );
        assert!(values.iter().any(|(k, v)| *k == "DB_PORT" && v == "5432"));
    }

    #[test]
    fn test_build_env_values_with_queue_redis() {
        let mut request = base_request();
        request.queue_service = QueueService::Horizon;
        request.queue_backend = QueueBackend::Redis;
        let ports = EnvServicePorts {
            redis_port: Some(6380),
            ..default_ports()
        };
        let values = build_env_values(&request, &ports, TEST_APP_URL);
        assert!(
            values
                .iter()
                .any(|(k, v)| *k == "CACHE_STORE" && v == "redis")
        );
        assert!(
            values
                .iter()
                .any(|(k, v)| *k == "QUEUE_CONNECTION" && v == "redis")
        );
        assert!(
            values
                .iter()
                .any(|(k, v)| *k == "REDIS_PORT" && v == "6380")
        );
    }

    #[test]
    fn test_build_env_values_with_queue_database() {
        let mut request = base_request();
        request.queue_service = QueueService::Native;
        request.queue_backend = QueueBackend::Database;
        let values = build_env_values(&request, &default_ports(), TEST_APP_URL);
        assert!(
            values
                .iter()
                .any(|(k, v)| *k == "QUEUE_CONNECTION" && v == "database")
        );
        assert!(!values.iter().any(|(k, _)| *k == "REDIS_PORT"));
    }

    fn writes(values: &[(&'static str, String)], key: &str) -> bool {
        values.iter().any(|(k, _)| *k == key)
    }

    fn queued_on(
        queue_service: QueueService,
        backend: QueueBackend,
    ) -> CreateLaravelProjectRequest {
        CreateLaravelProjectRequest {
            project_name: "My App".into(),
            queue_service,
            queue_backend: backend,
            ..base_request()
        }
    }

    #[test]
    fn a_redis_or_valkey_project_prefixes_its_connection_with_its_slug() {
        // Laravel 12's own spelling, `Str::slug(APP_NAME).'-database-'`,
        // applied to the slug: two display names can slug alike, two slugs
        // never do. APP_NAME stays the name the developer typed.
        for backend in [QueueBackend::Redis, QueueBackend::Valkey] {
            let request = queued_on(QueueService::Native, backend);
            let values = build_env_values(&request, &default_ports(), TEST_APP_URL);

            assert_eq!(env_value(&values, "REDIS_PREFIX"), "myapp-database-");
            for key in ["HORIZON_PREFIX", "APP_NAME", "CACHE_PREFIX"] {
                assert!(!writes(&values, key), "{key}");
            }
        }
    }

    #[test]
    fn a_horizon_project_prefixes_horizon_with_its_slug_too() {
        let request = queued_on(QueueService::Horizon, QueueBackend::Redis);
        let values = build_env_values(&request, &default_ports(), TEST_APP_URL);

        assert_eq!(env_value(&values, "REDIS_PREFIX"), "myapp-database-");
        assert_eq!(env_value(&values, "HORIZON_PREFIX"), "myapp-horizon:");
    }

    #[test]
    fn a_database_queue_writes_no_redis_prefix() {
        let request = queued_on(QueueService::Native, QueueBackend::Database);
        let values = build_env_values(&request, &default_ports(), TEST_APP_URL);

        assert!(!writes(&values, "REDIS_PREFIX"));
        assert!(!writes(&values, "HORIZON_PREFIX"));
    }

    #[test]
    fn two_names_that_slug_alike_get_two_redis_prefixes() {
        // `My App` and `my-app` both give `my_app` to `Str::slug`, and the
        // deduplication gives them two slugs.
        let first = caddy::sanitize_hostname("My App");
        let second = caddy::hostname_candidate(&caddy::sanitize_hostname("my-app"), 2);
        let request = queued_on(QueueService::Horizon, QueueBackend::Valkey);

        let prefixes = [first, second].map(|slug| {
            let app_url = format!("https://{slug}.dev.localhost");
            let values = build_env_values(&request, &default_ports(), &app_url);
            [
                env_value(&values, "REDIS_PREFIX").to_string(),
                env_value(&values, "HORIZON_PREFIX").to_string(),
            ]
        });

        assert_eq!(
            prefixes,
            [
                ["my-app-database-", "my-app-horizon:"],
                ["my-app-2-database-", "my-app-2-horizon:"],
            ]
        );
    }

    #[test]
    fn test_build_env_values_mailpit() {
        let request = base_request();
        let values = build_env_values(&request, &default_ports(), TEST_APP_URL);
        assert!(values.iter().any(|(k, v)| *k == "MAIL_PORT" && v == "1025"));
    }

    fn base_symfony_request() -> CreateSymfonyProjectRequest {
        CreateSymfonyProjectRequest {
            directory: "dir".into(),
            project_name: "myapp".into(),
            php_version: "8.4".into(),
            mode: crate::domain::projects::DevMode::Native,
            database: Database::Sqlite,
            project_type: SymfonyProjectType::Webapp,
            outdated_datastore_choices: OutdatedDatastoreChoices::default(),
        }
    }

    #[tokio::test]
    async fn symfony_mailpit_replaces_the_discarding_recipe() {
        let dir = tempfile::tempdir().unwrap();
        let env = dir.path().join(".env");
        tokio::fs::write(&env, "APP_SECRET=keep-me\nMAILER_DSN=null://null\n")
            .await
            .unwrap();
        configure_symfony_env(
            &base_symfony_request(),
            &default_ports(),
            dir.path(),
            TEST_APP_URL,
        )
        .await
        .unwrap();
        let content = tokio::fs::read_to_string(env).await.unwrap();
        assert!(content.contains("MAILER_DSN=smtp://127.0.0.1:1025"));
        assert!(!content.contains("null://null"));
        assert!(content.contains("APP_SECRET=keep-me"));
    }

    fn symfony_database_url_for(
        database: Database,
        ports: &EnvServicePorts,
        app_url: &str,
    ) -> String {
        let mut request = base_symfony_request();
        request.database = database;
        let values = build_symfony_env_values(&request, ports, app_url);
        values
            .into_iter()
            .find(|(key, _)| *key == "DATABASE_URL")
            .unwrap()
            .1
    }

    #[test]
    fn a_symfony_command_builds_the_urls_of_the_project() {
        let values =
            build_symfony_env_values(&base_symfony_request(), &default_ports(), TEST_APP_URL);
        assert_eq!(env_value(&values, "DEFAULT_URI"), TEST_APP_URL);
    }

    #[test]
    fn test_symfony_env_sqlite_url() {
        let url = symfony_database_url_for(Database::Sqlite, &default_ports(), TEST_APP_URL);
        // The doctrine-bundle recipe's own sqlite spelling: a file in var/,
        // per environment.
        assert_eq!(
            url,
            "\"sqlite:///%kernel.project_dir%/var/data_%kernel.environment%.db\""
        );
    }

    #[test]
    fn test_symfony_env_mysql_url() {
        let ports = EnvServicePorts {
            db_port: Some(3307),
            db_server_version: Some("8.0.40".into()),
            ..default_ports()
        };
        let url = symfony_database_url_for(Database::Mysql, &ports, TEST_APP_URL);
        assert_eq!(
            url,
            "\"mysql://root@127.0.0.1:3307/myapp?serverVersion=8.0.40&charset=utf8mb4\""
        );
    }

    #[test]
    fn test_symfony_env_mariadb_spells_mysql_scheme_with_marker() {
        // Doctrine has no mariadb:// scheme: the URL must be mysql:// plus a
        // serverVersion naming mariadb, which is also what the container
        // derivation keys the MariaDB engine on (env_services.rs).
        let ports = EnvServicePorts {
            db_port: Some(3310),
            db_server_version: Some("11.4.2".into()),
            ..default_ports()
        };
        let url = symfony_database_url_for(Database::Mariadb, &ports, TEST_APP_URL);
        assert_eq!(
            url,
            "\"mysql://root@127.0.0.1:3310/myapp?serverVersion=11.4.2-MariaDB&charset=utf8mb4\""
        );
    }

    #[test]
    fn test_symfony_env_postgresql_url() {
        let ports = EnvServicePorts {
            db_port: Some(5433),
            db_server_version: Some("17.2".into()),
            ..default_ports()
        };
        let url = symfony_database_url_for(Database::Postgresql, &ports, TEST_APP_URL);
        assert_eq!(
            url,
            "\"postgresql://root@127.0.0.1:5433/myapp?serverVersion=17.2&charset=utf8\""
        );
    }

    #[test]
    fn test_symfony_env_falls_back_to_pod_image_version() {
        // Container mode installs no native service: the serverVersion falls
        // back to the pinned pod image, exactly what the member will run.
        let url = symfony_database_url_for(Database::Mariadb, &default_ports(), TEST_APP_URL);
        assert!(
            url.contains("serverVersion=") && url.to_ascii_lowercase().contains("mariadb"),
            "fallback must keep the mariadb marker: {url}"
        );
        assert!(url.contains(":3306/"), "default port applies: {url}");
    }

    #[test]
    fn test_symfony_env_database_name_follows_sanitized_slug() {
        // Same #40 rule as Laravel: the database name derives from the
        // sanitized + deduplicated hostname slug, never the raw name.
        let url = symfony_database_url_for(
            Database::Postgresql,
            &default_ports(),
            "https://mon-projet-2.dev.localhost",
        );
        assert!(url.contains("/mon_projet_2?"), "got {url}");
    }

    #[test]
    fn test_database_name_from_app_url() {
        // The hostname label is already sanitized; hyphens (word separators
        // and dedup suffixes alike) become underscores.
        assert_eq!(database_name("https://myapp.dev.localhost"), "myapp");
        assert_eq!(database_name("https://my-app-2.dev.localhost"), "my_app_2");
    }

    #[test]
    fn test_database_name_sanitizes_defensively() {
        // An unexpected label (spaces, uppercase) still yields a bare
        // identifier, via the same sanitizer that produced the hostname.
        assert_eq!(database_name("My App"), "my_app");
        assert_eq!(database_name(""), "project");
    }

    #[test]
    fn test_db_database_derives_from_app_url_slug() {
        // Criterion of issue #40: an unsafe project name yields a DB_DATABASE
        // identical between .env, created database and container bootstrap,
        // all derived from the sanitized hostname slug, never the raw name.
        let mut request = base_request();
        request.project_name = "Mon Projet".into();
        request.database = Database::Mariadb;
        let values = build_env_values(
            &request,
            &default_ports(),
            "https://mon-projet-2.dev.localhost",
        );
        assert!(
            values
                .iter()
                .any(|(k, v)| *k == "DB_DATABASE" && v == "mon_projet_2"),
            "got {:?}",
            values.iter().find(|(k, _)| *k == "DB_DATABASE")
        );
    }

    #[test]
    fn test_app_url_uses_resolved_local_url_not_project_name() {
        // The served hostname is sanitized and deduplicated (e.g. a reserved or
        // duplicate name gets a "-2" suffix), so APP_URL must come from the
        // resolved local_url passed in, never from the raw project_name.
        let request = base_request(); // project_name = "myapp"
        let resolved = "https://myapp-2.dev.localhost";
        let values = build_env_values(&request, &default_ports(), resolved);
        assert!(
            values.iter().any(|(k, v)| *k == "APP_URL" && v == resolved),
            "APP_URL must equal the resolved local_url, got {:?}",
            values.iter().find(|(k, _)| *k == "APP_URL")
        );
    }
}
