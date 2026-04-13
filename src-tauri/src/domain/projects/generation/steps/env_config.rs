use crate::domain::projects::generation::env_editor::update_env_file;
use crate::domain::projects::generation::model::{
    CreateLaravelProjectRequest, Database, QueueBackend, QueueService,
};
use crate::domain::projects::generation::pipeline::EnvServicePorts;
use std::path::Path;

type Result<T> = crate::domain::projects::error::Result<T>;

/// Builds the env values for the project based on the request and resolved service ports.
pub fn build_env_values(
    request: &CreateLaravelProjectRequest,
    ports: &EnvServicePorts,
) -> Vec<(&'static str, String)> {
    let mut values: Vec<(&str, String)> = Vec::new();

    // App URL
    values.push((
        "APP_URL",
        format!("https://{}.dev.localhost", request.project_name),
    ));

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
        values.push(("DB_DATABASE", request.project_name.clone()));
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
) -> Result<()> {
    let values = build_env_values(request, ports);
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
        let values = build_env_values(&request, &default_ports());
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
        let values = build_env_values(&request, &default_ports());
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
        let values = build_env_values(&request, &ports);
        assert!(values.iter().any(|(k, v)| *k == "DB_PORT" && v == "3307"));
    }

    #[test]
    fn test_build_env_values_postgresql() {
        let mut request = base_request();
        request.database = Database::Postgresql;
        let values = build_env_values(&request, &default_ports());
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
        let values = build_env_values(&request, &ports);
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
        let values = build_env_values(&request, &default_ports());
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
        let values = build_env_values(&request, &default_ports());
        assert!(values.iter().any(|(k, v)| *k == "MAIL_PORT" && v == "1025"));
    }
}
