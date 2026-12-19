use super::*;
use serde_json::{Value, json};
use std::collections::BTreeMap;

const URL: &str = "https://my-site.dev.localhost";

fn request(language: &str, overrides: Value) -> Request {
    let mut extra = json!({
        "mode":"native","cacheStore":"default","sessionDriver":"default","queueConnection":"default",
        "broadcast":"default","search":"default","disk":"default","mailer":"default",
        "valkey":false,"scheduler":false,"octane":false,"horizon":false,"ssr":false
    });
    let mut request = json!({"language":language,"projectName":"demo","directory":"sites"});
    if language == "php" {
        request["php"] = json!({"version":"8.4","database":"pgsql","starter":"livewire","package":"",
          "authentication":"workos","teams":true,"classComponents":true,
          "testing":"pest","node":"no-node","boost":"boost","force":false});
    } else {
        extra["database"] = json!("postgresql");
    }
    extra
        .as_object_mut()
        .unwrap()
        .extend(overrides.as_object().unwrap().clone());
    request["extensions"] = extra;
    serde_json::from_value(request).unwrap()
}

fn ports() -> EnvServicePorts {
    EnvServicePorts {
        db_port: Some(13766),
        db_server_version: None,
        redis_port: Some(16380),
        typesense_port: Some(18108),
        garage_s3_port: Some(13900),
        garage_in_pod: false,
    }
}

#[test]
fn the_installer_never_receives_an_extension_or_a_hidden_flag() {
    for language in ["rust", "go", "php"] {
        let mut plain = request(language, json!({}));
        plain.extensions = None;
        let php = language == "php";
        let target = plain.language;
        for (field, key, common, php_only, compiled) in [
            (
                "cacheStore",
                "CACHE_STORE",
                "database redis failover",
                "array file octane storage memcached dynamodb",
                "memory discard",
            ),
            (
                "sessionDriver",
                "SESSION_DRIVER",
                "database redis file cookie",
                "array memcached dynamodb",
                "memory",
            ),
            (
                "queueConnection",
                "QUEUE_CONNECTION",
                "database redis sync sqs",
                "beanstalkd deferred background failover",
                "cloud discard",
            ),
            ("disk", "FILESYSTEM_DISK", "local public s3 garage", "", ""),
            (
                "search",
                if php { "SCOUT_DRIVER" } else { "SEARCH_ENGINE" },
                "database typesense meilisearch",
                "algolia collection",
                "turbopuffer discard",
            ),
            (
                "broadcast",
                "BROADCAST_CONNECTION",
                "log reverb",
                "null",
                "discard",
            ),
            (
                "mailer",
                "MAIL_MAILER",
                "log resend ses failover",
                "array smtp sendmail postmark roundrobin",
                "",
            ),
        ] {
            let (supported, other) = if php {
                (php_only, compiled)
            } else {
                (compiled, php_only)
            };
            for value in ["default", common, supported]
                .into_iter()
                .flat_map(str::split_whitespace)
            {
                let req = request(language, json!({(field):value,"octane":value=="octane"}));
                assert_eq!(req.args().unwrap(), plain.args().unwrap());
                let extra = req.extensions.unwrap();
                let settings: BTreeMap<_, _> =
                    extra.settings(target, &ports(), URL).into_iter().collect();
                let mut recipe = String::new();
                extra.delivery(target, &mut recipe, &mut String::new());
                if value == "default" {
                    assert!(!settings.contains_key(key));
                    assert!(!recipe.contains(&format!("ENV {key}=")));
                } else {
                    let driver = if value == "garage" { "s3" } else { value };
                    if value != "garage" {
                        assert_eq!(settings[key], driver);
                    }
                    assert!(recipe.contains(&format!("ENV {key}={driver}\n")));
                }
            }
            for value in other
                .split_whitespace()
                .chain(["bogus", "redis\nRUN bad", "--force", ""])
            {
                assert!(
                    request(language, json!({(field):value})).args().is_err(),
                    "{language} {field} {value}"
                );
            }
        }
    }
}

#[test]
fn engine_switch_changes_the_driver_and_the_url_together() {
    let manifest = r#"[dependencies]
laravel-rust = { version = "0.4", features = ["database-postgres","redis","sqs"] }
"#;
    let go = r#"import "go.laravel.com/db/postgres"
Drivers: []db.Driver{postgres.Driver},"#;
    for (db, driver, scheme) in [
        (Database::Sqlite, "sqlite", "sqlite"),
        (Database::Mysql, "mysql", "mysql"),
        (Database::Mariadb, "mysql", "mariadb"),
        (Database::Postgresql, "postgres", "postgres"),
    ] {
        let extra = request(
            "rust",
            json!({"disk":"garage","mailer":"ses","search":"typesense","queueConnection":"redis"}),
        )
        .extensions
        .unwrap();
        let cargo = compiled::rust_manifest(manifest, db, &extra).unwrap();
        let parsed = cargo.parse::<toml::Table>().unwrap();
        let features: Vec<_> = parsed["dependencies"]["laravel-rust"]["features"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(features[0], format!("database-{driver}"));
        assert_eq!(&features[1..], ["redis", "sqs", "s3", "search", "ses"]);
        let bootstrap = compiled::go_bootstrap(go, db).unwrap();
        assert!(bootstrap.contains(&format!("go.laravel.com/db/{driver}\"")));
        assert!(bootstrap.contains(&format!("{{{driver}.Driver}}")));
        for language in [Language::Go, Language::Rust] {
            let values: BTreeMap<_, _> = compiled::database_values(language, db, &ports(), URL)
                .into_iter()
                .collect();
            if db == Database::Sqlite {
                assert!(values["DATABASE_URL"].starts_with("sqlite:"));
                assert!(!values["DATABASE_URL"].contains("13766"));
            } else {
                assert_eq!(
                    values["DATABASE_URL"],
                    format!("{scheme}://root@127.0.0.1:13766/my_site")
                );
            }
            assert_eq!(
                values.get("DB_CONNECTION").map(String::as_str),
                (language == Language::Rust).then_some(scheme)
            );
        }
    }
    assert!(compiled::go_bootstrap("", Database::Sqlite).is_err());
    assert!(compiled::go_bootstrap(&go.repeat(2), Database::Mysql).is_err());
    let extra = request("rust", json!({})).extensions.unwrap();
    for manifest in ["[", "[dependencies]", "[dependencies]\nlaravel-rust='0.4'"] {
        assert!(compiled::rust_manifest(manifest, Database::Mysql, &extra).is_err());
    }
}

#[test]
fn only_selected_services_are_planned_and_secrets_stay_local() {
    for language in ["go", "rust", "php"] {
        for valkey in [false, true] {
            let php = language == "php";
            let req = request(
                language,
                json!({"valkey":valkey,"queueConnection":"redis","cacheStore":"redis","sessionDriver":"redis","disk":"garage","search":"typesense","broadcast":"reverb","scheduler":true,"ssr":!php}),
            );
            req.args().unwrap();
            let db = req.database().and_then(Database::service_type);
            let extra = req.extensions.unwrap();
            let plan = extra.requirements(db);
            assert_eq!(
                plan.datastores,
                [
                    ServiceType::PostgreSQL,
                    if valkey {
                        ServiceType::Valkey
                    } else {
                        ServiceType::Redis
                    }
                ]
            );
            assert_eq!(
                plan.singletons,
                [
                    ProjectSingleton::Reverb,
                    ProjectSingleton::Typesense,
                    ProjectSingleton::Garage
                ]
            );
            let env: BTreeMap<_, _> = extra
                .settings(req.language, &ports(), URL)
                .into_iter()
                .collect();
            assert_eq!(env["CACHE_PREFIX"], "my-site_cache_");
            assert_eq!(env["TYPESENSE_PORT"], "18108");
            assert!(!env["REVERB_APP_SECRET"].is_empty());
            if php {
                assert_eq!(env["REDIS_PORT"], "16380");
                assert_eq!(env["SCOUT_PREFIX"], "my-site_");
            } else {
                assert_eq!(env["REDIS_URL"], "redis://127.0.0.1:16380");
                assert_eq!(env["REDIS_QUEUE"], "my-site");
                assert_eq!(env["SEARCH_PREFIX"], "my-site_");
                assert_eq!(env["INERTIA_SSR"], "true");
                assert!(!env.contains_key("SCOUT_DRIVER"));
            }
            let mut recipe =
                "RUN npm run build\nCOPY --from=assets /app/public ./public\n".to_string();
            let mut notes = String::new();
            extra.delivery(req.language, &mut recipe, &mut notes);
            assert!(notes.contains("schedule:run") && notes.contains("queue:work"));
            assert_eq!(recipe.contains("npm run build:ssr"), !php);
            for secret in [
                URL,
                "127.0.0.1",
                "16380",
                "18108",
                &env["REVERB_APP_SECRET"],
                &env["TYPESENSE_API_KEY"],
            ] {
                assert!(!recipe.contains(secret) && !notes.contains(secret));
            }
        }
    }
}

#[test]
fn incompatible_cross_product_is_rejected_before_launch() {
    for language in ["rust", "go"] {
        for extra in [
            json!({"database":null}),
            json!({"mode":"container"}),
            json!({"octane":true}),
            json!({"horizon":true,"queueConnection":"redis"}),
            json!({"valkey":true}),
        ] {
            assert!(request(language, extra).args().is_err());
        }
    }
    for extra in [
        json!({"database":"sqlite"}),
        json!({"ssr":true}),
        json!({"cacheStore":"octane"}),
        json!({"horizon":true}),
        json!({"queueConnection":"failover","valkey":true}),
    ] {
        assert!(request("php", extra).args().is_err());
    }
    let mut req = request(
        "php",
        json!({"mode":"container","horizon":true,"queueConnection":"redis","octane":true}),
    );
    req.args().unwrap();
    assert!(
        req.extensions
            .as_ref()
            .unwrap()
            .requirements(Some(ServiceType::PostgreSQL))
            .datastores
            .is_empty()
    );
    req.php.as_mut().unwrap().database = "sqlsrv".into();
    assert!(req.args().is_err());
    req.php.as_mut().unwrap().database = "sqlite".into();
    req.php.as_mut().unwrap().version = "8.2".into();
    assert!(req.args().is_err());
}

#[test]
fn workers_and_scheduler_follow_the_queue_driver() {
    for language in [Language::Rust, Language::Go] {
        for scheduler in [false, true] {
            for connection in [
                "sync", "discard", "database", "redis", "cloud", "sqs", "default",
            ] {
                let extra = request(
                    "go",
                    json!({"queueConnection":connection,"scheduler":scheduler}),
                )
                .extensions
                .unwrap();
                let package=compiled::scripts(r#"{"scripts":{"dev:queue":"worker","dev:vite":"vp dev","dev:server":"server","build":"original"}}"#,language,&extra).unwrap();
                let scripts = serde_json::from_str::<Value>(&package).unwrap()["scripts"].clone();
                let dev = scripts["dev"].as_str().unwrap();
                let worker = !matches!(connection, "sync" | "discard");
                assert_eq!(scripts["build"], "original");
                assert_eq!(scripts["dev:queue"].is_string(), worker);
                assert_eq!(dev.contains("dev:queue"), worker);
                assert_eq!(dev.contains("dev:schedule"), scheduler);
                if scheduler {
                    let script = scripts["dev:schedule"].as_str().unwrap();
                    assert!(script.ends_with("schedule:work"));
                    assert_eq!(script.starts_with("cargo"), language == Language::Rust);
                }
            }
        }
    }
}
