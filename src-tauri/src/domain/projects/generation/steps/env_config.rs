use crate::domain::projects::generation::env_editor::update_env_file;
use crate::domain::projects::generation::model::{
    CreateLaravelProjectRequest, Database, QueueBackend, QueueService,
};
use crate::domain::projects::generation::pipeline::EnvServicePorts;
use crate::domain::services::caddy;
use std::path::Path;

type Result<T> = crate::domain::projects::error::Result<T>;

/// Derives the project's database name from its resolved `APP_URL`.
///
/// The URL's first hostname label is the sanitized + deduplicated project slug
/// (see `generate_unique_hostname`); hyphens become underscores so the result
/// stays a bare identifier on MariaDB, MySQL and PostgreSQL. The container pod
/// bootstraps its database from `DB_DATABASE` in the `.env`, so this single
/// derivation covers both modes.
pub fn database_name(app_url: &str) -> String {
    let host = app_url.split("://").nth(1).unwrap_or(app_url);
    let label = host.split(['.', ':', '/']).next().unwrap_or(host);
    caddy::sanitize_hostname(label).replace('-', "_")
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
    let (connection, default_port) = match request.database {
        Database::Sqlite => ("sqlite", None),
        Database::Mysql => ("mysql", Some(3306u16)),
        Database::Mariadb => ("mariadb", Some(3306)),
        Database::Postgresql => ("pgsql", Some(5432)),
    };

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

    const TEST_APP_URL: &str = "https://myapp.dev.localhost";

    fn base_request() -> CreateLaravelProjectRequest {
        CreateLaravelProjectRequest {
            directory: "dir".into(),
            project_name: "myapp".into(),
            php_version: "8.4".into(),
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
            redis_port: None,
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
            redis_port: None,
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
            db_port: None,
            redis_port: Some(6380),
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

    #[test]
    fn test_build_env_values_mailpit() {
        let request = base_request();
        let values = build_env_values(&request, &default_ports(), TEST_APP_URL);
        assert!(values.iter().any(|(k, v)| *k == "MAIL_PORT" && v == "1025"));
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
        // identical between .env, created database and container bootstrap —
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
