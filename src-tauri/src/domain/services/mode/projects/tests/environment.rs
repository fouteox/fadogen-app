use super::*;

#[tokio::test]
async fn stateful_services_derive_from_the_project_env() {
    // The Project model stores no service list: the .env is the source
    // of truth the app itself reads (issue #48), so the pod members
    // derive from the same keys.
    let (_dir, pool, reference_dir) = setup().await;
    php_repo::set_default_php_version(&pool, "8.4")
        .await
        .unwrap();
    let created = create_project(&pool, "envful", "8.4", None).await;
    write_env(
        "envful",
        "DB_CONNECTION=mariadb\nDB_PORT=3307\nDB_DATABASE=envful\nDB_USERNAME=root\nDB_PASSWORD=\nCACHE_STORE=redis\nREDIS_PORT=6379\n",
    );

    let pods = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
        .await
        .unwrap()
        .pods;

    let pod = &pods[0];
    let database = pod.database.as_ref().expect("database derived");
    assert_eq!(database.engine, DatabaseEngine::MariaDb);
    assert_eq!(database.port, 3307);
    assert_eq!(database.database, "envful");
    // No native Valkey installed: the redis-protocol cache is Redis.
    let cache = pod.cache.as_ref().expect("cache derived");
    assert_eq!(cache.engine, CacheEngine::Redis);
    assert_eq!(cache.port, 6379);
    // The stateful members and their named volumes reach the Units, the
    // volumes keyed by the project's persistent identity (its database
    // id, so a later project reusing the slug never mounts them) and by
    // the major: with no native instance installed, the project takes
    // the highest major the catalog pins (ADR 0025).
    let key: String = created
        .id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(8)
        .collect();
    let names: Vec<String> = pod.units().iter().map(Quadlet::file_name).collect();
    assert_eq!(
        names,
        [
            "fadogen-envful.pod".to_string(),
            "fadogen-envful-php.container".to_string(),
            format!("fadogen-envful-{key}-mariadb12-data.volume"),
            "fadogen-envful-db.container".to_string(),
            format!("fadogen-envful-{key}-redis8-data.volume"),
            "fadogen-envful-cache.container".to_string(),
        ]
    );
}

#[tokio::test]
async fn a_project_without_env_gets_no_stateful_member() {
    let (_dir, pool, reference_dir) = setup().await;
    php_repo::set_default_php_version(&pool, "8.4")
        .await
        .unwrap();
    create_project(&pool, "envless", "8.4", None).await;
    let env = std::path::Path::new(&existing_project_path("envless")).join(".env");
    // The shared test tree persists across runs: make sure no previous
    // test left a .env behind.
    let _ = std::fs::remove_file(&env);

    let pods = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
        .await
        .unwrap()
        .pods;

    assert_eq!(pods[0].database, None);
    assert_eq!(pods[0].cache, None);
}

#[tokio::test]
async fn an_unreadable_env_refuses_its_project_alone() {
    // Silently dropping the database member because the .env cannot be
    // read would deposit a pod whose app has no database: only NotFound
    // means "no services".
    let (_dir, pool, reference_dir) = setup().await;
    php_repo::set_default_php_version(&pool, "8.4")
        .await
        .unwrap();
    create_project(&pool, "envbroken", "8.4", None).await;
    let env = std::path::Path::new(&existing_project_path("envbroken")).join(".env");
    let _ = std::fs::remove_file(&env);
    let _ = std::fs::remove_dir_all(&env);
    // A directory under the .env name: readable as a path, not a file.
    std::fs::create_dir(&env).unwrap();

    let resolved = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
        .await
        .expect("the loop survives one project's refusal");
    std::fs::remove_dir_all(&env).unwrap();

    assert!(resolved.pods.is_empty());
    let (_, failure) = resolved.refused.first().expect("refusal recorded");
    assert!(matches!(failure, ServiceError::InitFailed(d) if d.contains(".env")));
}
