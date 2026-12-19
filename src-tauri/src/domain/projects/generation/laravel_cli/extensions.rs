//! Fadogen's post-install settings are independent of Laravel CLI's flag parser.
use super::{Database, DevMode, Language, LaravelExtensions, Request, Result, invalid};
use crate::domain::projects::generation::{
    NativeDatabase,
    pipeline::EnvServicePorts,
    prerequisites::ServiceRequirements,
    process::{CommandRunner, GenerationTooling},
    steps::{database, env_config, packages},
};
use crate::domain::services::{datastore::model::ServiceType, singleton::ProjectSingleton};
use crate::domain::units::catalog::CacheEngine;
use crate::shared::event_emitter::EventEmitter;
use std::{ffi::OsStr, path::Path};

mod compiled;
mod php;
#[cfg(test)]
mod tests;

impl LaravelExtensions {
    pub(super) fn validate(&self, request: &Request) -> Result<()> {
        let php = request.language == Language::Php;
        if php == self.database.is_some() {
            return Err(invalid("Select the database once for the target framework"));
        }
        if let Some(runtime) = self.runtime.as_deref()
            && (php || !matches!(runtime, "watch" | "direct" | "release"))
        {
            return Err(invalid("Invalid Laravel development command"));
        }
        if let Some(sms) = self.sms.as_deref()
            && (php || !matches!(sms, "log" | "telnyx"))
        {
            return Err(invalid("Invalid Laravel SMS sender"));
        }
        if self.queue_search == Some(true)
            && (!matches!(
                self.search.as_str(),
                "typesense" | "meilisearch" | "turbopuffer" | "algolia"
            ) || matches!(self.queue_connection.as_str(), "sync" | "discard"))
        {
            return Err(invalid(
                "Queued indexing needs an external search index and an asynchronous queue",
            ));
        }
        if !php && (self.mode != DevMode::Native || self.octane || self.horizon) {
            return Err(invalid(
                "The PHP pod, Octane and Horizon require Laravel PHP",
            ));
        }
        if self.ssr && php {
            return Err(invalid(
                "The bundled Inertia SSR script requires Laravel Rust or Go",
            ));
        }
        if cfg!(windows) && self.horizon && self.mode == DevMode::Native {
            return Err(invalid("Horizon requires pcntl in native mode"));
        }
        if self.horizon && self.queue_connection != "redis" {
            return Err(invalid("Horizon requires Redis or Valkey"));
        }
        if self.valkey && !self.needs_redis() {
            return Err(invalid("Valkey needs a Redis connection"));
        }
        if let Some(options) = &request.php {
            if options.database == "sqlsrv" && self.mode == DevMode::Container {
                return Err(invalid("SQL Server is external to the Fadogen PHP pod"));
            }
            if self.octane && options.version == "8.2" {
                return Err(invalid("Octane requires PHP 8.3 or later"));
            }
        }
        let check = |value: &str, common: &[&str], php_only: &[&str], compiled: &[&str]| {
            value == "default"
                || common.contains(&value)
                || (if php { php_only } else { compiled }).contains(&value)
        };
        if !check(
            self.log_channel.as_deref().unwrap_or("default"),
            &["stderr", "daily"],
            &[
                "stack",
                "single",
                "monthly",
                "slack",
                "papertrail",
                "syslog",
                "errorlog",
                "null",
            ],
            &["stdout", "stderr,daily", "laravel-cloud-socket"],
        ) || !check(
            &self.cache_store,
            &["database", "redis", "failover"],
            &[
                "file",
                "storage",
                "array",
                "octane",
                "memcached",
                "dynamodb",
            ],
            &["memory", "discard"],
        ) || (self.cache_store == "octane" && !self.octane)
            || !check(
                &self.session_driver,
                &["database", "redis", "file", "cookie"],
                &["array", "memcached", "dynamodb"],
                &["memory"],
            )
            || !check(
                &self.queue_connection,
                &["database", "redis", "sync", "sqs"],
                &["beanstalkd", "deferred", "background", "failover"],
                &["cloud", "discard"],
            )
            || !check(&self.broadcast, &["log", "reverb"], &["null"], &["discard"])
            || !check(
                &self.search,
                &["database", "typesense", "meilisearch"],
                &["collection", "algolia"],
                &["turbopuffer", "discard"],
            )
            || !check(&self.disk, &["local", "public", "s3", "garage"], &[], &[])
            || !check(
                &self.mailer,
                &["log", "resend", "ses", "failover"],
                &["smtp", "array", "postmark", "sendmail", "roundrobin"],
                &[],
            )
        {
            return Err(invalid("Unsupported Laravel driver for this language"));
        }
        Ok(())
    }

    pub fn needs_redis(&self) -> bool {
        self.cache_store == "redis"
            || self.session_driver == "redis"
            || self.queue_connection == "redis"
    }

    pub fn cache_engine(&self) -> Option<CacheEngine> {
        self.needs_redis().then_some(if self.valkey {
            CacheEngine::Valkey
        } else {
            CacheEngine::Redis
        })
    }

    pub fn cache_service(&self) -> Option<ServiceType> {
        self.needs_redis().then_some(if self.valkey {
            ServiceType::Valkey
        } else {
            ServiceType::Redis
        })
    }

    pub fn requirements(&self, database: Option<ServiceType>) -> ServiceRequirements {
        let mut singletons = vec![];
        if self.broadcast == "reverb" {
            singletons.push(ProjectSingleton::Reverb);
        }
        if self.search == "typesense" {
            singletons.push(ProjectSingleton::Typesense);
        }
        if self.disk == "garage" {
            singletons.push(ProjectSingleton::Garage);
        }
        ServiceRequirements {
            datastores: if self.mode == DevMode::Native {
                database.into_iter().chain(self.cache_service()).collect()
            } else {
                vec![]
            },
            singletons,
            mode: self.mode,
            outdated_choices: self.outdated_datastore_choices.clone(),
        }
    }

    // Local and production settings share the same validated driver names.
    // Only the local environment receives the managed ports and credentials.
    fn driver_settings(&self, language: Language) -> impl Iterator<Item = (&'static str, &str)> {
        let php = language == Language::Php;
        let setting = |value| match value {
            Some(true) => "true",
            Some(false) => "false",
            None => "default",
        };
        [
            ("CACHE_STORE", self.cache_store.as_str()),
            ("SESSION_DRIVER", self.session_driver.as_str()),
            ("SESSION_ENCRYPT", setting(self.encrypt_sessions)),
            ("QUEUE_CONNECTION", self.queue_connection.as_str()),
            ("BROADCAST_CONNECTION", self.broadcast.as_str()),
            ("FILESYSTEM_DISK", self.disk.as_str()),
            ("MAIL_MAILER", self.mailer.as_str()),
            ("SMS_SENDER", self.sms.as_deref().unwrap_or("default")),
            (
                "LOG_CHANNEL",
                self.log_channel.as_deref().unwrap_or("default"),
            ),
            (
                if php { "SCOUT_DRIVER" } else { "SEARCH_ENGINE" },
                self.search.as_str(),
            ),
            (
                if php { "SCOUT_QUEUE" } else { "SEARCH_QUEUE" },
                setting(self.queue_search),
            ),
        ]
        .into_iter()
        .filter(|(_, driver)| *driver != "default")
    }

    fn settings(
        &self,
        language: Language,
        ports: &EnvServicePorts,
        url: &str,
    ) -> Vec<(&'static str, String)> {
        let slug = env_config::project_slug(url);
        let mut values = vec![("APP_URL", url.to_owned())];
        for (key, value) in self.driver_settings(language) {
            if value != "garage" {
                values.push((key, value.to_owned()));
            }
        }
        if self.needs_redis() {
            let port = ports.redis_port.unwrap_or(6379);
            values.push(("CACHE_PREFIX", format!("{slug}_cache_")));
            if language == Language::Php {
                values.extend([
                    ("REDIS_HOST", "127.0.0.1".into()),
                    ("REDIS_PORT", port.to_string()),
                    ("REDIS_PREFIX", format!("{slug}-database-")),
                ]);
                if self.horizon {
                    values.push(("HORIZON_PREFIX", format!("{slug}-horizon:")));
                }
            } else {
                values.extend([
                    ("REDIS_URL", format!("redis://127.0.0.1:{port}")),
                    ("REDIS_QUEUE", slug.clone()),
                ]);
            }
        }
        if self.search != "default" {
            values.push((
                if language == Language::Php {
                    "SCOUT_PREFIX"
                } else {
                    "SEARCH_PREFIX"
                },
                format!("{slug}_"),
            ));
        }
        if self.search == "typesense" {
            use crate::domain::services::typesense::model::TYPESENSE_DEFAULT_PORT;
            values.extend(
                packages::typesense_env_values(
                    ports.typesense_port.unwrap_or(TYPESENSE_DEFAULT_PORT),
                )
                .into_iter()
                .filter(|(key, _)| *key != "SCOUT_DRIVER"),
            );
        }
        if self.broadcast == "reverb" {
            values.extend(packages::reverb_env_values());
        }
        if self.ssr {
            values.push(("INERTIA_SSR", "true".into()));
        }
        values
    }
}

impl Request {
    pub fn database(&self) -> Option<Database> {
        if let Some(php) = &self.php {
            match php.database.as_str() {
                "mysql" => Some(Database::Mysql),
                "mariadb" => Some(Database::Mariadb),
                "pgsql" => Some(Database::Postgresql),
                "default" | "sqlite" => Some(Database::Sqlite),
                _ => None,
            }
        } else {
            self.extensions.as_ref()?.database
        }
    }
}

pub struct Installation<'a> {
    pub request: &'a Request,
    pub root: &'a Path,
    pub path: &'a OsStr,
    pub ports: &'a EnvServicePorts,
    pub native: Option<&'a NativeDatabase>,
    pub tooling: Option<&'a GenerationTooling>,
    pub url: &'a str,
    pub emitter: &'a EventEmitter,
}

impl Installation<'_> {
    pub async fn configure(&self, runner: &impl CommandRunner) -> Result<()> {
        self.request.args()?;
        let Some(extra) = &self.request.extensions else {
            return Ok(());
        };
        let env = self.root.join(".env");
        if !env.symlink_metadata()?.is_file() {
            return Err(invalid("Expected a regular Laravel .env"));
        }
        let mut values = extra.settings(self.request.language, self.ports, self.url);
        if let Some(native) = self.native {
            database::create_database(
                runner,
                native,
                &env_config::database_name(self.url),
                self.emitter,
            )
            .await?;
        }
        if extra.disk == "garage" {
            packages::configure_garage(self.ports, self.root, self.url).await?;
        }
        if let Some(options) = &self.request.php {
            self.php(runner, extra, options, &mut values).await
        } else {
            self.compiled(runner, extra, &mut values).await
        }
    }
}

impl LaravelExtensions {
    /// Production inherits driver choices, never the developer's credentials or ports.
    pub(crate) fn delivery(&self, language: Language, recipe: &mut String, notes: &mut String) {
        let php = language == Language::Php;
        for (key, value) in self.driver_settings(language) {
            let value = if value == "garage" { "s3" } else { value };
            recipe.push_str(&format!("ENV {key}={value}\n"));
        }
        if self.sms.as_deref() == Some("telnyx") {
            notes
                .push_str("Set SMS_FROM, TELNYX_KEY and TELNYX_MESSAGING_PROFILE_ID for Telnyx.\n");
        }
        if self.queue_connection == "cloud" {
            notes.push_str(
                "Laravel Cloud supplies LARAVEL_CLOUD_MANAGED_QUEUES_CONFIG and the queue agent.\n",
            );
        }
        let bin = if php { "php artisan" } else { "/app/web" };
        if let Some(db) = self.database {
            let driver = match db {
                Database::Sqlite => "sqlite",
                Database::Postgresql => "postgres",
                Database::Mysql => "mysql",
                Database::Mariadb => "mariadb",
            };
            if language == Language::Rust {
                recipe.push_str(&format!("ENV DB_CONNECTION={driver}\n"));
            }
            notes.push_str(&format!("Set DATABASE_URL for {driver} on the target. Run {bin} migrate once before serving traffic. Persist storage outside the image.\n"));
        }
        if self.needs_redis() {
            notes.push_str("Set REDIS_URL for the target Redis or Valkey instance. Use a separate queue and cache prefix for each application.\n");
        }
        if self.cache_store == "memcached" || self.session_driver == "memcached" {
            notes.push_str("Enable the PHP memcached extension and configure MEMCACHED_HOST.\n");
        }
        if self.queue_connection == "beanstalkd" {
            notes.push_str("Configure BEANSTALKD_QUEUE_HOST on the worker and web server.\n");
        }
        if self.scheduler {
            notes.push_str(&format!("Run {bin} schedule:run every minute.\n"));
        }
        if !matches!(
            self.queue_connection.as_str(),
            "sync" | "discard" | "deferred" | "background"
        ) {
            let worker = if self.horizon {
                "horizon"
            } else {
                "queue:work"
            };
            notes.push_str(&format!(
                "Run {bin} {worker} as a separate worker for asynchronous jobs.\n"
            ));
        }
        if self.ssr {
            let assets = "COPY --from=assets /app/public ./public";
            let with_ssr =
                format!("{assets}\nCOPY --from=assets /app/bootstrap/ssr ./bootstrap/ssr");
            *recipe = recipe
                .replace("npm run build\n", "npm run build:ssr\n")
                .replace(assets, &with_ssr);
            notes.push_str("Run the generated bootstrap/ssr/app.js in a Node 24 companion process and enable INERTIA_SSR once reachable.\n");
        }
        if matches!(self.disk.as_str(), "garage" | "s3") {
            notes.push_str(
                "Configure an S3 bucket, endpoint, region and credentials on the server.\n",
            );
        }
        if self.broadcast == "reverb" {
            notes.push_str(
                "Configure Reverb and set public VITE_REVERB_* values before the frontend build.\n",
            );
        }
        if self.search != "default" {
            notes
                .push_str("Configure the production search engine and isolate its index prefix.\n");
        }
        notes.push_str("Configure external mail and queue providers separately. Local credentials and service endpoints are excluded.\n");
    }
}
