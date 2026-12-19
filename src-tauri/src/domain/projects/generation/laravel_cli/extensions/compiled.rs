use super::*;
use crate::infra::command::silent_cmd;
use std::fs;

fn driver(database: Database) -> &'static str {
    match database {
        Database::Sqlite => "sqlite",
        Database::Mysql | Database::Mariadb => "mysql",
        Database::Postgresql => "postgres",
    }
}

pub(super) fn rust_manifest(
    content: &str,
    database: Database,
    extra: &LaravelExtensions,
) -> Result<String> {
    let mut doc = content
        .parse::<toml_edit::DocumentMut>()
        .map_err(|e| invalid(&e.to_string()))?;
    let features = doc
        .get_mut("dependencies")
        .and_then(|d| d.get_mut("laravel-rust"))
        .and_then(|d| d.get_mut("features"))
        .and_then(toml_edit::Item::as_array_mut)
        .ok_or_else(|| invalid("Missing laravel-rust feature list"))?;
    let db = format!("database-{}", driver(database));
    features.retain(|v| {
        !matches!(
            v.as_str(),
            Some("database-postgres" | "database-mysql" | "database-sqlite")
        )
    });
    features.insert(0, db.as_str());
    for (name, enabled) in [
        ("redis", extra.needs_redis()),
        ("s3", matches!(extra.disk.as_str(), "s3" | "garage")),
        ("search", extra.search != "default"),
        ("ses", matches!(extra.mailer.as_str(), "ses" | "failover")),
        (
            "sqs",
            matches!(extra.queue_connection.as_str(), "sqs" | "cloud"),
        ),
    ] {
        if enabled && !features.iter().any(|v| v.as_str() == Some(name)) {
            features.push(name);
        }
    }
    Ok(doc.to_string())
}

pub(super) fn go_bootstrap(content: &str, database: Database) -> Result<String> {
    let name = driver(database);
    let path = r#""go.laravel.com/db/postgres""#;
    if content.matches(path).count() != 1 || content.matches("postgres.Driver").count() != 1 {
        return Err(invalid(
            "Expected the Laravel Go PostgreSQL driver registration",
        ));
    }
    Ok(content
        .replace(path, &format!(r#""go.laravel.com/db/{name}""#))
        .replace("postgres.Driver", &format!("{name}.Driver")))
}

pub(super) fn database_values(
    language: Language,
    database: Database,
    ports: &EnvServicePorts,
    url: &str,
) -> Vec<(&'static str, String)> {
    let scheme = if database == Database::Mariadb {
        "mariadb"
    } else {
        driver(database)
    };
    let address = match database.service_type() {
        None if language == Language::Rust => {
            "sqlite://storage/app/database.sqlite?mode=rwc".into()
        }
        None => "sqlite:storage/database.sqlite".into(),
        Some(service) => format!(
            "{scheme}://root@127.0.0.1:{}/{}",
            ports.db_port.unwrap_or(service.default_port()),
            env_config::database_name(url)
        ),
    };
    let mut values = vec![("DATABASE_URL", address)];
    if language == Language::Rust {
        values.push(("DB_CONNECTION", scheme.to_owned()));
    }
    values
}

/// Fadogen runs dev:* scripts individually. Keep the starter's aggregate
/// npm command in sync for developers who use laravel dev in the terminal.
pub(super) fn scripts(
    content: &str,
    language: Language,
    extra: &LaravelExtensions,
) -> Result<String> {
    let mut json: serde_json::Value =
        serde_json::from_str(content).map_err(|e| invalid(&e.to_string()))?;
    let scripts = json
        .get_mut("scripts")
        .and_then(|s| s.as_object_mut())
        .ok_or_else(|| invalid("Missing Laravel npm scripts"))?;
    let command = match (language, extra.runtime.as_deref()) {
        (Language::Rust, Some("direct")) => Some("cargo run --quiet --"),
        (Language::Rust, Some("release")) => Some("cargo run --quiet --release --"),
        (Language::Go, Some("direct")) => Some("go run ."),
        (Language::Go, Some("release")) => Some("go run -trimpath -ldflags=\"-s -w\" ."),
        _ => None,
    };
    if let Some(program) = command {
        scripts.insert("dev:server".into(), program.into());
        scripts.insert("dev:queue".into(), format!("{program} queue:work").into());
    }
    let mut jobs = vec!["server"];
    if matches!(extra.queue_connection.as_str(), "discard" | "sync") {
        scripts.remove("dev:queue");
    } else {
        jobs.push("queue");
    }
    if extra.scheduler {
        let program = command.unwrap_or(if language == Language::Rust {
            "cargo run --quiet --"
        } else {
            "go run ."
        });
        scripts.insert(
            "dev:schedule".into(),
            format!("{program} schedule:work").into(),
        );
        jobs.push("schedule");
    }
    jobs.push("vite");
    let commands = jobs
        .iter()
        .map(|name| format!(r#""npm run dev:{name}""#))
        .collect::<Vec<_>>()
        .join(" ");
    scripts.insert(
        "dev".into(),
        format!(
            "concurrently --kill-others --names {} {commands}",
            jobs.join(",")
        )
        .into(),
    );
    serde_json::to_string_pretty(&json)
        .map(|s| s + "\n")
        .map_err(|e| invalid(&e.to_string()))
}

impl Installation<'_> {
    pub(super) async fn compiled(
        &self,
        runner: &impl CommandRunner,
        extra: &LaravelExtensions,
        values: &mut Vec<(&'static str, String)>,
    ) -> Result<()> {
        let language = self.request.language;
        let db = extra.database.ok_or_else(|| invalid("Missing database"))?;
        let root = self.root;
        let rust = language == Language::Rust;
        let file = root.join(if rust {
            "Cargo.toml"
        } else {
            "bootstrap/app.go"
        });
        let content = fs::read_to_string(&file)?;
        let updated = if rust {
            rust_manifest(&content, db, extra)?
        } else {
            go_bootstrap(&content, db)?
        };
        let changed = updated != content;
        if changed {
            fs::write(&file, updated)?;
        }
        if db == Database::Sqlite {
            fs::create_dir_all(root.join("storage/app"))?;
        }
        values.extend(database_values(language, db, self.ports, self.url));
        packages::update_project_env(root, values, "Laravel configuration").await?;
        if matches!(extra.runtime.as_deref(), Some("direct" | "release"))
            || extra.scheduler
            || matches!(extra.queue_connection.as_str(), "sync" | "discard")
        {
            let path = root.join("package.json");
            fs::write(
                &path,
                scripts(&fs::read_to_string(&path)?, language, extra)?,
            )?;
        }
        let run = async |program: &str, args: &[&str]| -> Result<()> {
            let mut cmd = silent_cmd(program);
            cmd.current_dir(root).env("PATH", self.path).args(args);
            runner.run(cmd, program, Some(self.emitter)).await?;
            Ok(())
        };
        if !rust && changed {
            run("go", &["mod", "tidy"]).await?;
        }
        // Rebuild with the selected drivers before committing the new lockfiles.
        if rust {
            run("cargo", &["run", "--quiet", "--", "migrate"]).await?;
        } else {
            let binary = root.join(if cfg!(windows) { "app.exe" } else { "app" });
            run(
                "go",
                &[
                    "build",
                    "-o",
                    if cfg!(windows) { "app.exe" } else { "app" },
                    ".",
                ],
            )
            .await?;
            let mut cmd = silent_cmd(binary);
            cmd.current_dir(root).arg("migrate");
            runner
                .run(cmd, "Laravel Go migrations", Some(self.emitter))
                .await?;
        }
        Ok(())
    }
}
