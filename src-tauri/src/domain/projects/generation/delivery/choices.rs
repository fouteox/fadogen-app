use super::{laravel, symfony};
use crate::domain::projects::DevMode;
use crate::domain::projects::generation::model::{
    fixtures::{base_request, base_symfony_request},
    *,
};

const DATABASES: [(Database, &str); 4] = [
    (Database::Sqlite, "sqlite"),
    (Database::Mysql, "mysql"),
    (Database::Mariadb, "mariadb"),
    (Database::Postgresql, "pgsql"),
];

#[test]
fn application_features_compose_with_every_database_queue_and_asset_tool() {
    for (database, driver) in DATABASES {
        for (service, backend, connection, worker) in [
            (QueueService::None, QueueBackend::Redis, "sync", None),
            (
                QueueService::Native,
                QueueBackend::Database,
                "database",
                Some("queue:work"),
            ),
            (
                QueueService::Native,
                QueueBackend::Valkey,
                "redis",
                Some("queue:work"),
            ),
            (
                QueueService::Native,
                QueueBackend::Redis,
                "redis",
                Some("queue:work"),
            ),
            (
                QueueService::Horizon,
                QueueBackend::Redis,
                "redis",
                Some("horizon"),
            ),
            (
                QueueService::Horizon,
                QueueBackend::Valkey,
                "redis",
                Some("horizon"),
            ),
        ] {
            for (manager, command) in [
                (JsPackageManager::Npm, "npm ci"),
                (JsPackageManager::Yarn, "corepack yarn install"),
                (JsPackageManager::Pnpm, "corepack pnpm install"),
                (JsPackageManager::Bun, "bun install"),
            ] {
                for version in ["8.2", "8.3", "8.4", "8.5", "8.6"] {
                    for flags in 0..32 {
                        let request = CreateLaravelProjectRequest {
                            database,
                            php_version: version.into(),
                            queue_service: service,
                            queue_backend: backend,
                            js_package_manager: manager,
                            octane: flags & 1 != 0,
                            task_scheduler: flags & 2 != 0,
                            reverb: flags & 4 != 0,
                            scout: flags & 8 != 0,
                            s3_storage: flags & 16 != 0,
                            ..base_request()
                        };
                        let output = super::render_laravel(&request, true, Some("1.4.2"));
                        if version == "8.2" && request.octane {
                            assert!(output.is_err(), "Octane requires a FrankenPHP image");
                            continue;
                        }
                        let (recipe, notes) = output.unwrap();
                        assert!(
                            recipe.starts_with(&format!(
                                "FROM docker.io/serversideup/php:{version}."
                            ))
                        );
                        assert_eq!(recipe.contains("-fpm-nginx-"), version == "8.2");
                        let env = |key: &str| {
                            recipe
                                .lines()
                                .filter_map(|s| s.strip_prefix("ENV "))
                                .flat_map(str::split_whitespace)
                                .find_map(|s| {
                                    s.split_once('=')
                                        .filter(|(k, _)| *k == key)
                                        .map(|(_, value)| value)
                                })
                        };
                        assert_eq!(env("DB_CONNECTION"), Some(driver));
                        assert_eq!(env("QUEUE_CONNECTION"), Some(connection));
                        assert_eq!(
                            env("CACHE_STORE"),
                            (connection == "redis").then_some("redis")
                        );
                        assert_eq!(env("SCOUT_DRIVER"), request.scout.then_some("typesense"));
                        assert_eq!(env("FILESYSTEM_DISK"), request.s3_storage.then_some("s3"));
                        assert_eq!(recipe.contains("octane:start"), request.octane);
                        assert_eq!(notes.contains("schedule:run"), request.task_scheduler);
                        assert_eq!(notes.contains("reverb:start"), request.reverb);
                        for name in ["queue:work", "horizon"] {
                            assert_eq!(notes.contains(name), worker == Some(name));
                        }
                        assert!(recipe.contains(command), "{request:?}");
                        assert_eq!(
                            recipe.contains("oven/bun:1.4.2 "),
                            manager == JsPackageManager::Bun
                        );
                        assert!(!recipe.contains("__BUN_VERSION__"));
                    }
                }
            }
        }
    }
}

#[test]
fn production_follows_the_scaffolded_assets_in_both_local_modes() {
    for mode in [DevMode::Native, DevMode::Container] {
        for starter_kit in [
            StarterKit::None,
            StarterKit::React,
            StarterKit::Vue,
            StarterKit::Livewire,
            StarterKit::Custom,
        ] {
            for (manager, build) in [
                (JsPackageManager::Npm, "npm run build"),
                (JsPackageManager::Pnpm, "corepack pnpm run build"),
                (JsPackageManager::Yarn, "corepack yarn run build"),
                (JsPackageManager::Bun, "bun run build"),
            ] {
                let dir = tempfile::tempdir().unwrap();
                let root = dir.path();
                let with_assets = starter_kit != StarterKit::Custom;
                if with_assets {
                    std::fs::write(
                        root.join("package.json"),
                        r#"{"scripts":{"build":"vite build"}}"#,
                    )
                    .unwrap();
                }
                let request = CreateLaravelProjectRequest {
                    mode,
                    starter_kit,
                    js_package_manager: manager,
                    ..base_request()
                };
                laravel(root, &request, Some("1.4.2")).unwrap();
                let recipe = std::fs::read_to_string(root.join("Containerfile")).unwrap();
                assert_eq!(
                    recipe.contains(build),
                    with_assets,
                    "{mode:?} {starter_kit:?} {manager:?}"
                );
                assert_eq!(recipe.contains("node:"), with_assets);
                assert!(!recipe.contains("SCOUT_DRIVER") && !recipe.contains("FILESYSTEM_DISK"));
            }
        }
    }
}

#[test]
fn symfony_targets_the_requested_php_line_and_leaves_connection_details_to_the_server() {
    for version in ["8.2", "8.3", "8.4", "8.5", "8.6"] {
        for project_type in [
            SymfonyProjectType::Webapp,
            SymfonyProjectType::Api,
            SymfonyProjectType::Microservice,
        ] {
            for (database, _) in DATABASES {
                let dir = tempfile::tempdir().unwrap();
                let request = CreateSymfonyProjectRequest {
                    database,
                    php_version: version.into(),
                    project_type,
                    ..base_symfony_request()
                };
                symfony(dir.path(), &request).unwrap();
                let recipe = std::fs::read_to_string(dir.path().join("Containerfile")).unwrap();
                assert!(recipe.starts_with(&format!("FROM docker.io/serversideup/php:{version}.")));
                let guide = std::fs::read_to_string(dir.path().join("DEPLOYMENT.md")).unwrap();
                assert!(guide.contains(&format!("DATABASE_URL for {database:?}")));
                assert!(!recipe.contains("DATABASE_URL"));
                assert_eq!(
                    recipe.contains("asset-map:compile"),
                    project_type == SymfonyProjectType::Webapp
                );
            }
        }
    }
}

#[test]
fn a_manifest_without_a_runnable_build_script_needs_no_node_or_bun_version() {
    for manifest in [
        "{}",
        r#"{"scripts":{"dev":"vite"}}"#,
        r#"{"scripts":{"build":"  "}}"#,
    ] {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("package.json"), manifest).unwrap();
        laravel(dir.path(), &base_request(), None).unwrap();
        let recipe = std::fs::read_to_string(dir.path().join("Containerfile")).unwrap();
        assert!(!recipe.contains("node:") && !recipe.contains("oven/bun"));
    }
}

#[test]
fn bad_bun_versions_and_broken_manifests_stop_before_any_release_is_written() {
    for version in [
        None,
        Some(""),
        Some("latest"),
        Some("1..0"),
        Some("1.2.3\nRUN injected"),
        Some("1.2.3:tag"),
        Some("1.2.3.4"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("package.json"),
            r#"{"scripts":{"build":"vite build"}}"#,
        )
        .unwrap();
        assert!(laravel(dir.path(), &base_request(), version).is_err());
        assert_eq!(dir.path().read_dir().unwrap().count(), 1);
    }
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("package.json"), "{").unwrap();
    assert!(laravel(dir.path(), &base_request(), Some("1.4.2")).is_err());
    assert_eq!(dir.path().read_dir().unwrap().count(), 1);
}

#[test]
fn disabling_workers_runs_dispatched_jobs_synchronously() {
    let dir = tempfile::tempdir().unwrap();
    laravel(dir.path(), &base_request(), None).unwrap();
    let recipe = std::fs::read_to_string(dir.path().join("Containerfile")).unwrap();
    assert!(
        recipe
            .lines()
            .any(|line| line == "ENV QUEUE_CONNECTION=sync")
    );
}
