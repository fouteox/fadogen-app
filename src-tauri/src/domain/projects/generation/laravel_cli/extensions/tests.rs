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
    use crate::domain::projects::processes::plan;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut cases = 0;
    for language in ["rust", "go"] {
        for runtime in ["watch", "direct", "release"] {
            for scheduler in [false, true] {
                for connection in [
                    "sync", "discard", "database", "redis", "cloud", "sqs", "default",
                ] {
                    let req = request(
                        language,
                        json!({"runtime":runtime,"queueConnection":connection,"scheduler":scheduler}),
                    );
                    req.args().unwrap();
                    let extra = req.extensions.as_ref().unwrap();
                    let starter = r#"{"scripts":{"dev:queue":"worker","dev:vite":"vp dev","dev:server":"server","build":"original"}}"#;
                    let package = compiled::scripts(starter, req.language, extra).unwrap();
                    std::fs::write(root.join("package.json"), &package).unwrap();
                    let values = extra
                        .settings(req.language, &ports(), URL)
                        .into_iter()
                        .map(|(key, value)| format!("{key}={value}\n"))
                        .collect::<String>();
                    std::fs::write(root.join(".env"), values).unwrap();
                    let stack = plan::native(root, req.server(), &[], None).unwrap();
                    let scripts =
                        serde_json::from_str::<Value>(&package).unwrap()["scripts"].clone();
                    let dev = scripts["dev"].as_str().unwrap();
                    let worker = !matches!(connection, "sync" | "discard");
                    assert_eq!(scripts["build"], "original");
                    for (name, enabled) in [
                        ("dev:server", true),
                        ("dev:vite", true),
                        ("dev:queue", worker),
                        ("dev:schedule", scheduler),
                    ] {
                        assert_eq!(scripts[name].is_string(), enabled);
                        assert_eq!(dev.contains(name), enabled);
                        assert_eq!(
                            stack.processes.iter().filter(|p| p.name == name).count(),
                            usize::from(enabled)
                        );
                    }
                    if scheduler {
                        let script = scripts["dev:schedule"].as_str().unwrap();
                        assert!(script.ends_with("schedule:work"));
                        assert_eq!(script.starts_with("cargo"), language == "rust");
                    }
                    cases += 1;
                }
            }
        }
    }
    assert_eq!(cases, 84);
}

#[test]
fn application_settings_require_valid_providers_and_runtime_options() {
    for language in ["go", "rust", "php"] {
        let php = language == "php";
        let req = request(
            language,
            json!({"encryptSessions":true,"search":"typesense","queueSearch":true,"logChannel":"daily"}),
        );
        req.args().unwrap();
        let extra = req.extensions.unwrap();
        let env: BTreeMap<_, _> = extra
            .settings(req.language, &ports(), URL)
            .into_iter()
            .collect();
        assert_eq!(env["SESSION_ENCRYPT"], "true");
        assert_eq!(env["LOG_CHANNEL"], "daily");
        assert_eq!(
            env[if php { "SCOUT_QUEUE" } else { "SEARCH_QUEUE" }],
            "true"
        );
        for options in [
            json!({"runtime":"shell"}),
            json!({"sms":"unknown"}),
            json!({"logChannel":"daily\nRUN bad"}),
            json!({"queueSearch":true}),
            json!({"search":"typesense","queueSearch":true,"queueConnection":"sync"}),
        ] {
            assert!(request(language, options).args().is_err());
        }
        for channel in [
            "default",
            "daily",
            "stderr",
            "single",
            "stack",
            "monthly",
            "slack",
            "papertrail",
            "syslog",
            "errorlog",
            "null",
            "stdout",
            "stderr,daily",
            "laravel-cloud-socket",
        ] {
            let expected = match channel {
                "default" | "daily" | "stderr" => true,
                "stdout" | "stderr,daily" | "laravel-cloud-socket" => !php,
                _ => php,
            };
            assert_eq!(
                request(language, json!({"logChannel":channel}))
                    .args()
                    .is_ok(),
                expected
            );
        }
        for sender in ["log", "telnyx"] {
            let req = request(language, json!({"sms":sender}));
            assert_eq!(req.args().is_ok(), !php);
            if !php {
                let mut recipe = String::new();
                req.extensions
                    .unwrap()
                    .delivery(req.language, &mut recipe, &mut String::new());
                assert!(recipe.contains(&format!("ENV SMS_SENDER={sender}\n")));
            }
        }
        for mode in ["watch", "direct", "release"] {
            let req = request(language, json!({"runtime":mode,"scheduler":true}));
            assert_eq!(req.args().is_ok(), !php);
            if php {
                continue;
            }
            let package = compiled::scripts(
                r#"{"scripts":{"dev:server":"watcher","dev:queue":"worker","dev:vite":"vp dev"}}"#,
                req.language,
                &req.extensions.unwrap(),
            )
            .unwrap();
            let package = serde_json::from_str::<Value>(&package).unwrap();
            let scripts = &package["scripts"];
            if mode == "watch" {
                assert_eq!(scripts["dev:server"], "watcher");
            } else {
                let command = scripts["dev:server"].as_str().unwrap();
                assert_eq!(command.starts_with("cargo"), language == "rust");
                assert_eq!(
                    command.contains("--release") || command.contains("-trimpath"),
                    mode == "release"
                );
                assert_eq!(scripts["dev:queue"], format!("{command} queue:work"));
                assert_eq!(scripts["dev:schedule"], format!("{command} schedule:work"));
            }
        }
    }
}

#[test]
fn composer_dependencies_cover_selected_adapters_without_unrelated_packages() {
    assert!(
        request("php", json!({}))
            .extensions
            .unwrap()
            .composer_packages()
            .is_empty()
    );
    for (key, option, package) in [
        ("disk", "garage", "league/flysystem-aws-s3-v3:^3.0"),
        ("disk", "s3", "league/flysystem-aws-s3-v3:^3.0"),
        ("search", "typesense", "typesense/typesense-php"),
        ("search", "database", "laravel/scout"),
        ("search", "meilisearch", "meilisearch/meilisearch-php"),
        ("search", "algolia", "algolia/algoliasearch-client-php"),
        ("mailer", "postmark", "symfony/postmark-mailer"),
        ("mailer", "roundrobin", "symfony/postmark-mailer"),
        ("mailer", "resend", "resend/resend-php"),
        ("mailer", "ses", "aws/aws-sdk-php"),
        ("queueConnection", "sqs", "aws/aws-sdk-php"),
        ("queueConnection", "beanstalkd", "pda/pheanstalk"),
        ("sessionDriver", "dynamodb", "aws/aws-sdk-php"),
        ("cacheStore", "dynamodb", "aws/aws-sdk-php"),
    ] {
        let req = request("php", json!({(key):option}));
        req.args().unwrap();
        let packages = req.extensions.unwrap().composer_packages();
        assert!(packages.contains(&package));
        assert_eq!(packages.contains(&"laravel/scout"), key == "search");
    }
}

#[test]
fn echo_handles_react_vue_plain_javascript_and_existing_constraints() {
    for (framework, adapter) in [
        ("react", "@laravel/echo-react"),
        ("vue", "@laravel/echo-vue"),
        ("svelte", ""),
    ] {
        let package = json!({"dependencies":{(framework):"*","pusher-js":"^8.1.0"},"scripts":{"build":"vite build"}});
        let installed = php::echo_manifest(&package.to_string()).unwrap();
        let result = serde_json::from_str::<Value>(&installed).unwrap();
        assert_eq!(result["dependencies"], package["dependencies"]);
        assert_eq!(result["scripts"], package["scripts"]);
        assert!(result["devDependencies"]["laravel-echo"].is_string());
        assert!(result["devDependencies"]["pusher-js"].is_null());
        for name in ["@laravel/echo-react", "@laravel/echo-vue"] {
            assert_eq!(result["devDependencies"][name].is_string(), adapter == name);
        }
        assert_eq!(php::echo_manifest(&installed).unwrap(), installed);
    }
    assert!(php::echo_manifest("[]").is_err());
}

#[tokio::test]
async fn deferred_echo_rebuilds_the_lock_and_ignores_local_credentials() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let req = request(
        "php",
        json!({"broadcast":"reverb","octane":true,"scheduler":true,"queueConnection":"sync"}),
    );
    for (file, content) in [
        (".env", "APP_KEY=sensitive"),
        (".gitignore", "!.env"),
        ("package-lock.json", "{}"),
        ("package.json", r#"{"scripts":{"build":"vite build"}}"#),
    ] {
        std::fs::write(root.join(file), content).unwrap();
    }
    crate::domain::projects::generation::delivery::cli(root, &req)
        .await
        .unwrap();
    let recipe = std::fs::read_to_string(root.join("Containerfile")).unwrap();
    assert!(recipe.contains("npm install --ignore-scripts &&"));
    assert!(recipe.contains("octane:start"));
    assert!(!recipe.contains("sensitive"));
    let guide = std::fs::read_to_string(root.join("DEPLOYMENT.md")).unwrap();
    assert!(guide.contains("schedule:run"));
    let repo = gix::open(root).unwrap();
    assert!(
        repo.head_tree()
            .unwrap()
            .lookup_entry_by_path(".env")
            .unwrap()
            .is_none()
    );
}
