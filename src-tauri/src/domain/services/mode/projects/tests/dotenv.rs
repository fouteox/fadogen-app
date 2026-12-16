use super::*;

#[tokio::test]
async fn the_symfony_dotenv_cascade_overrides_the_base_file() {
    // Symfony's loadEnv layers .env.local and .env.<APP_ENV>[.local]
    // over .env, later files winning, what the app reads natively.
    // A Laravel project simply has none of the override files.
    let (_dir, pool, reference_dir) = setup().await;
    php_repo::set_default_php_version(&pool, "8.4")
        .await
        .unwrap();
    create_project(&pool, "cascade", "8.4", None).await;
    let root = existing_project_path("cascade");
    let root = std::path::Path::new(&root);
    // The cascade is Symfony's loader semantics: gated on the project
    // actually being one.
    std::fs::write(
        root.join("composer.json"),
        r#"{"require":{"symfony/framework-bundle":"^7.2"}}"#,
    )
    .unwrap();
    std::fs::write(
        root.join(".env"),
        "DATABASE_URL=mysql://root@127.0.0.1:3306/base
",
    )
    .unwrap();
    std::fs::write(
        root.join(".env.local"),
        "DATABASE_URL=pgsql://app:pw@127.0.0.1:5433/real
",
    )
    .unwrap();
    std::fs::write(
        root.join(".env.dev"),
        "REDIS_URL=redis://127.0.0.1:6380
",
    )
    .unwrap();

    let pods = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
        .await
        .unwrap()
        .pods;
    std::fs::remove_file(root.join(".env.local")).unwrap();
    std::fs::remove_file(root.join(".env.dev")).unwrap();

    let pod = &pods[0];
    let database = pod.database.as_ref().expect("database derived");
    assert_eq!(database.engine, DatabaseEngine::PostgreSql);
    assert_eq!(database.port, 5433);
    assert_eq!(database.database, "real");
    // The APP_ENV default is dev: .env.dev applied too.
    assert_eq!(pod.cache.as_ref().expect("cache derived").port, 6380);
}

#[tokio::test]
async fn a_symfony_env_dist_is_the_base_when_env_is_absent() {
    // loadEnv loads .env.dist as the base configuration when .env does
    // not exist.
    let (_dir, pool, reference_dir) = setup().await;
    php_repo::set_default_php_version(&pool, "8.4")
        .await
        .unwrap();
    create_project(&pool, "disty", "8.4", None).await;
    let root = existing_project_path("disty");
    let root = std::path::Path::new(&root);
    std::fs::write(
        root.join("composer.json"),
        r#"{"require":{"symfony/framework-bundle":"^7.2"}}"#,
    )
    .unwrap();
    let _ = std::fs::remove_file(root.join(".env"));
    std::fs::write(
        root.join(".env.dist"),
        "DATABASE_URL=pgsql://root@127.0.0.1:5433/disty
",
    )
    .unwrap();

    let pods = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
        .await
        .unwrap()
        .pods;

    let database = pods[0].database.as_ref().expect("database derived");
    assert_eq!(database.engine, DatabaseEngine::PostgreSql);
    assert_eq!(database.port, 5433);
}

#[tokio::test]
async fn a_laravel_project_reads_only_its_base_env() {
    // Laravel loads .env alone: an .env.local left by another tool must
    // not override the derivation of a non-Symfony project.
    let (_dir, pool, reference_dir) = setup().await;
    php_repo::set_default_php_version(&pool, "8.4")
        .await
        .unwrap();
    create_project(&pool, "notsf", "8.4", None).await;
    let root = existing_project_path("notsf");
    let root = std::path::Path::new(&root);
    std::fs::write(root.join(".env"), "DB_CONNECTION=mariadb\nDB_PORT=3306\n").unwrap();
    std::fs::write(root.join(".env.local"), "DB_PORT=9999\n").unwrap();

    let pods = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
        .await
        .unwrap()
        .pods;
    std::fs::remove_file(root.join(".env.local")).unwrap();

    assert_eq!(pods[0].database.as_ref().expect("database").port, 3306);
}

#[tokio::test]
async fn a_passwordless_non_root_mysql_user_is_reconciled_after_bootstrap() {
    let (_dir, pool, reference_dir) = setup().await;
    php_repo::set_default_php_version(&pool, "8.4")
        .await
        .unwrap();
    create_project(&pool, "nopass", "8.4", None).await;
    write_env(
        "nopass",
        "DB_CONNECTION=mariadb\nDB_USERNAME=app\nDB_PASSWORD=\n",
    );

    let pods = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
        .await
        .unwrap()
        .pods;
    let database = pods[0].database.as_ref().unwrap();
    assert_eq!(database.username, "app");
    assert!(database.password.is_empty());
    assert!(!database.administrator_password.is_empty());
}

#[tokio::test]
async fn an_explicit_project_php_version_wins_over_the_default() {
    let (_dir, pool, reference_dir) = setup().await;
    php_repo::set_default_php_version(&pool, "8.4")
        .await
        .unwrap();
    create_project(&pool, "legacy", "8.3", None).await;

    let pods = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
        .await
        .unwrap()
        .pods;

    assert_eq!(pods[0].image, catalog::frankenphp_image("8.3").unwrap());
    assert_eq!(pods[0].image.tag, "8.3.37-frankenphp-v5.2.4");
}
