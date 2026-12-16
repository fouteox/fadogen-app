use super::*;

#[tokio::test]
async fn the_cache_member_follows_the_native_instance_that_listens_on_its_own_port() {
    // The .env only ever says `redis` and a port. The project's native
    // instance is the installed cache that listens on THAT port, and its
    // flavour and its major become the member's (ADR 0025), another
    // instance on another port belongs to another project.
    let (_dir, pool, reference_dir) = setup().await;
    php_repo::set_default_php_version(&pool, "8.4")
        .await
        .unwrap();
    create_project(&pool, "cachey", "8.4", None).await;
    write_env("cachey", "SESSION_DRIVER=redis\n");
    register_native_service(&pool, ServiceType::Valkey, "9", 6379).await;

    let pods = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
        .await
        .unwrap()
        .pods;
    let cache = pods[0].cache.as_ref().expect("cache derived");
    assert_eq!(cache.engine, CacheEngine::Valkey);
    assert_eq!(cache.image.repository, "docker.io/valkey/valkey");

    // Redis installed alongside, on another port: it is not this
    // project's instance, and the member stays Valkey.
    register_native_service(&pool, ServiceType::Redis, "8", 6380).await;
    let pods = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
        .await
        .unwrap()
        .pods;
    assert_eq!(
        pods[0].cache.as_ref().expect("cache derived").engine,
        CacheEngine::Valkey
    );
}

#[tokio::test]
async fn a_deposited_cache_member_keeps_its_engine_against_a_native_instance() {
    // Second rank of the order, right behind the birth gesture: the
    // engine is the one read back from the member already deposited,
    // the reference copy IS the state (ADR 0017), and a native
    // instance of the other flavour that starts listening on the
    // project's own port does not take it back (ADR 0025).
    let (_dir, pool, reference_dir) = setup().await;
    php_repo::set_default_php_version(&pool, "8.4")
        .await
        .unwrap();
    let project = create_project(&pool, "borncachey", "8.4", None).await;
    write_env("borncachey", "SESSION_DRIVER=redis\n");
    let slug = slug_from_local_url(&project).expect("slug");

    // Born with Valkey: the birth gesture settles the engine.
    let pod = resolve_project_pod(
        &pool,
        &php_root(&reference_dir),
        &reference_dir,
        &project.id,
        true,
        Some(CacheEngine::Valkey),
        NativeBuilds::all_served(),
    )
    .await
    .unwrap();
    let (_, member) = catalog::project_cache(&pod.spec()).expect("cache member");
    std::fs::write(
        reference_dir.join(catalog::project_cache_file_name(&slug)),
        member.render(),
    )
    .unwrap();

    // A native Redis is installed later on the port the `.env` names,
    // which is what the reconciliation at every app launch resolves
    // against. Every later resolution still reads the engine and the
    // major back off that copy: the member holds the keys, and its
    // volume is keyed by both.
    register_native_service(&pool, ServiceType::Redis, "8", 6379).await;
    let pod = resolve_project_pod(
        &pool,
        &php_root(&reference_dir),
        &reference_dir,
        &project.id,
        true,
        None,
        NativeBuilds::all_served(),
    )
    .await
    .unwrap();
    let cache = pod.cache.as_ref().expect("cache derived");
    assert_eq!(cache.engine, CacheEngine::Valkey);
    assert_eq!(cache.image.repository, "docker.io/valkey/valkey");
}

#[tokio::test]
async fn a_deposited_database_member_keeps_its_major_against_a_native_instance() {
    // The member holds the rows and its volume is keyed by its major,
    // so a native instance of another major installed later for another
    // project does not pull it down at the next launch (ADR 0025). The
    // resolution reads the same answer the switch-back plan does.
    let (_dir, pool, reference_dir) = setup().await;
    php_repo::set_default_php_version(&pool, "8.4")
        .await
        .unwrap();
    let project = create_project(&pool, "rowful", "8.4", None).await;
    write_env("rowful", "DB_CONNECTION=mariadb\nDB_PORT=3306\n");
    let slug = slug_from_local_url(&project).expect("slug");
    std::fs::write(
        reference_dir.join(catalog::project_database_file_name(&slug)),
        "Image=docker.io/library/mariadb:12.3.3\n",
    )
    .unwrap();
    register_native_service(&pool, ServiceType::MariaDB, "11", 3306).await;

    let pods = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
        .await
        .unwrap()
        .pods;
    let database = pods[0].database.as_ref().expect("database derived");
    assert_eq!(catalog::image_major(&database.image.tag), "12");
    let (volume, _) = catalog::project_database(&pods[0].spec()).expect("database member");
    assert_eq!(
        volume.file_name(),
        format!(
            "fadogen-rowful-{}-mariadb12-data.volume",
            pods[0].volume_key
        )
    );
}

#[tokio::test]
async fn a_deposited_cache_major_the_catalog_dropped_refuses_its_project_alone() {
    // The member's major outranks the native instance, so a major the
    // catalog has stopped pinning an image for refuses this project
    // instead of silently moving its keys onto the instance's volume
    // (ADR 0025). Its way out is the switch back native, which copies.
    let (_dir, pool, reference_dir) = setup().await;
    php_repo::set_default_php_version(&pool, "8.4")
        .await
        .unwrap();
    let refused = create_project(&pool, "stale", "8.4", None).await;
    write_env("stale", "SESSION_DRIVER=redis\n");
    let slug = slug_from_local_url(&refused).expect("slug");
    std::fs::write(
        reference_dir.join(catalog::project_cache_file_name(&slug)),
        "Image=docker.io/library/redis:7.4.1\n",
    )
    .unwrap();
    // The instance that used to decide, and would have taken the member
    // to its own major without a word.
    register_native_service(&pool, ServiceType::Redis, "8", 6379).await;
    create_project(&pool, "fine", "8.4", None).await;
    write_env("fine", "SESSION_DRIVER=redis\n");

    let resolved = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
        .await
        .unwrap();
    assert_eq!(resolved.pods.len(), 1);
    assert_eq!(resolved.pods[0].slug, "fine");
    assert_eq!(resolved.refused.len(), 1);
    assert_eq!(resolved.refused[0].0, refused.id);
    assert!(matches!(
        resolved.refused[0].1,
        ServiceError::NoDatastoreImage { ref service, ref version, .. }
            if service == "Redis" && version == "7"
    ));
}

#[tokio::test]
async fn a_deposited_database_major_the_catalog_dropped_refuses_its_project_alone() {
    // Same refusal as the cache's, for the same reason: a member whose
    // major the catalog pins no image for is refused alone instead of
    // being moved onto the native instance's major, which would leave
    // its rows in the volume the old major keyed (ADR 0025). Its way
    // out is the switch back native, which copies them.
    let (_dir, pool, reference_dir) = setup().await;
    php_repo::set_default_php_version(&pool, "8.4")
        .await
        .unwrap();
    let refused = create_project(&pool, "dropped", "8.4", None).await;
    write_env("dropped", "DB_CONNECTION=mariadb\nDB_PORT=3306\n");
    let slug = slug_from_local_url(&refused).expect("slug");
    std::fs::write(
        reference_dir.join(catalog::project_database_file_name(&slug)),
        "Image=docker.io/library/mariadb:9.7.1\n",
    )
    .unwrap();
    register_native_service(&pool, ServiceType::MariaDB, "11", 3306).await;
    create_project(&pool, "sound", "8.4", None).await;
    write_env("sound", "DB_CONNECTION=mariadb\nDB_PORT=3306\n");

    let resolved = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
        .await
        .unwrap();
    assert_eq!(resolved.pods.len(), 1);
    assert_eq!(resolved.pods[0].slug, "sound");
    assert_eq!(resolved.refused.len(), 1);
    assert_eq!(resolved.refused[0].0, refused.id);
    assert!(matches!(
        resolved.refused[0].1,
        ServiceError::NoDatastoreImage { ref service, ref version, .. }
            if service == "MariaDB" && version == "9"
    ));
}

#[tokio::test]
async fn a_major_the_catalog_pins_no_image_for_refuses_its_project_alone() {
    // A native major Fadogen serves but pins no image for cannot run in
    // Container mode. The refusal is per project, exactly like a PHP
    // version without FrankenPHP image (ADR 0025): every other pod still
    // resolves.
    let (_dir, pool, reference_dir) = setup().await;
    php_repo::set_default_php_version(&pool, "8.4")
        .await
        .unwrap();
    let refused = create_project(&pool, "unpinned", "8.4", None).await;
    write_env("unpinned", "DB_CONNECTION=pgsql\nDB_PORT=5499\n");
    register_native_service(&pool, ServiceType::PostgreSQL, "13", 5499).await;
    create_project(&pool, "fine", "8.4", None).await;
    write_env("fine", "DB_CONNECTION=pgsql\nDB_DATABASE=fine\n");

    let resolved = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
        .await
        .unwrap();
    assert_eq!(resolved.pods.len(), 1);
    assert_eq!(resolved.pods[0].slug, "fine");
    assert_eq!(resolved.refused.len(), 1);
    assert_eq!(resolved.refused[0].0, refused.id);
    assert!(matches!(
        resolved.refused[0].1,
        ServiceError::NoDatastoreImage { ref service, ref version, .. }
            if service == "PostgreSQL" && version == "13"
    ));
}

#[tokio::test]
async fn the_database_member_carries_the_major_of_its_native_instance() {
    // End to end: the `.env` names an engine and a port, the installed
    // services name the major, and the member's image, volume and data
    // mount all follow it (ADR 0025).
    let (_dir, pool, reference_dir) = setup().await;
    php_repo::set_default_php_version(&pool, "8.4")
        .await
        .unwrap();
    create_project(&pool, "majorful", "8.4", None).await;
    write_env(
        "majorful",
        "DB_CONNECTION=pgsql\nDB_PORT=5433\nDB_DATABASE=majorful\n",
    );
    register_native_service(&pool, ServiceType::PostgreSQL, "18", 5433).await;

    let pods = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
        .await
        .unwrap()
        .pods;
    let database = pods[0].database.as_ref().expect("database derived");
    assert_eq!(catalog::image_major(&database.image.tag), "18");
    let (volume, container) = catalog::project_database(&pods[0].spec()).expect("database member");
    assert_eq!(
        volume.file_name(),
        format!(
            "fadogen-majorful-{}-postgresql18-data.volume",
            pods[0].volume_key
        )
    );
    // The 18 image moved its volume up from /var/lib/postgresql/data.
    assert!(
        container.render().contains(":/var/lib/postgresql\n"),
        "{}",
        container.render()
    );
}
