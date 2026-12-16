use super::*;

#[tokio::test]
async fn a_shared_member_on_a_port_the_pod_already_binds_refuses_its_project() {
    // Every member shares the pod's network namespace. A Typesense on
    // 8080 is fine natively and takes FrankenPHP's port as a member:
    // one of the two would never start, and every pass would fail the
    // same way. The project is refused alone, with the port named.
    let (_dir, pool, reference_dir) = setup().await;
    php_repo::set_default_php_version(&pool, "8.4")
        .await
        .unwrap();
    let project = create_project(&pool, "clashing", "8.4", None).await;
    let php_root = php_root(&reference_dir);
    let resolve = |builds| {
        resolve_project_pod(
            &pool,
            &php_root,
            &reference_dir,
            &project.id,
            true,
            None,
            builds,
        )
    };
    for (env, port) in [
        ("TYPESENSE_PORT=8080\n", "8080"),
        // Garage's own S3 port inside the pod.
        (
            "TYPESENSE_PORT=3900\nAWS_ENDPOINT=http://127.0.0.1:3900\n\
             AWS_ACCESS_KEY_ID=GK6661646f67656e3067617261\n",
            "3900",
        ),
        ("TYPESENSE_PORT=6379\nSESSION_DRIVER=redis\n", "6379"),
        // Its own peering port: one member, two listeners.
        ("TYPESENSE_PORT=8107\n", "8107"),
    ] {
        write_env(
            "clashing",
            &format!(
                "SCOUT_DRIVER=typesense\nTYPESENSE_HOST=127.0.0.1\n\
                 TYPESENSE_API_KEY=fadogen-typesense-key\n{env}"
            ),
        );
        let failure = resolve(no_shared_build()).await.unwrap_err().to_string();
        assert!(failure.contains(port), "{failure}");
        // The same `.env` where Typesense is native binds nothing in
        // the pod: nothing to refuse, as before.
        resolve(NativeBuilds::all_served()).await.unwrap();
    }
}

#[tokio::test]
async fn a_database_on_the_frankenphp_port_refuses_its_project() {
    // Once the database is a member, a `DB_PORT=8080` takes
    // FrankenPHP's port, in a pod that carries no shared member: the
    // project is refused, the clash named.
    let (_dir, pool, reference_dir) = setup().await;
    php_repo::set_default_php_version(&pool, "8.4")
        .await
        .unwrap();
    let project = create_project(&pool, "frankenport", "8.4", None).await;
    write_env("frankenport", "DB_CONNECTION=mariadb\nDB_PORT=8080\n");

    let failure = resolve_project_pod(
        &pool,
        &php_root(&reference_dir),
        &reference_dir,
        &project.id,
        true,
        None,
        NativeBuilds::all_served(),
    )
    .await
    .expect_err("the database takes FrankenPHP's port");

    assert!(
        matches!(
            &failure,
            ServiceError::InvalidInput(detail)
                if ["frankenport", "database", "PHP", "8080"]
                    .iter()
                    .all(|named| detail.contains(named))
        ),
        "{failure:?}"
    );
}

#[tokio::test]
async fn a_database_and_a_cache_on_one_port_refuse_their_project() {
    // Two members of one pod cannot listen on one port: the second
    // would never start, at every pass.
    let (_dir, pool, reference_dir) = setup().await;
    php_repo::set_default_php_version(&pool, "8.4")
        .await
        .unwrap();
    let project = create_project(&pool, "twinports", "8.4", None).await;
    write_env(
        "twinports",
        "DB_CONNECTION=pgsql\nDB_PORT=6380\nCACHE_STORE=redis\nREDIS_PORT=6380\n",
    );

    let failure = resolve_project_pod(
        &pool,
        &php_root(&reference_dir),
        &reference_dir,
        &project.id,
        true,
        None,
        NativeBuilds::all_served(),
    )
    .await
    .expect_err("the cache takes the database's port");

    assert!(
        matches!(
            &failure,
            ServiceError::InvalidInput(detail)
                if ["twinports", "cache", "database", "6380"]
                    .iter()
                    .all(|named| detail.contains(named))
        ),
        "{failure:?}"
    );
}

#[tokio::test]
async fn a_port_clash_in_one_pod_refuses_its_project_alone() {
    // Every pass over all the pods reads the bulk resolution: a clash
    // in one `.env` is recorded under its project, and every other pod
    // still resolves (ADR 0025).
    let (_dir, pool, reference_dir) = setup().await;
    php_repo::set_default_php_version(&pool, "8.4")
        .await
        .unwrap();
    let clashing = create_project(&pool, "portclash", "8.4", None).await;
    write_env("portclash", "DB_CONNECTION=mariadb\nDB_PORT=8080\n");
    create_project(&pool, "portsound", "8.4", None).await;
    write_env("portsound", "DB_CONNECTION=mariadb\nDB_PORT=3306\n");

    let resolved = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
        .await
        .expect("the loop survives one project's refusal");

    assert_eq!(
        resolved
            .pods
            .iter()
            .map(|pod| pod.slug.as_str())
            .collect::<Vec<_>>(),
        ["portsound"],
        "every other pod still resolves"
    );
    let (refused_id, failure) = resolved
        .refused
        .first()
        .expect("the refusal is recorded under its project");
    assert_eq!(refused_id, &clashing.id);
    assert!(
        matches!(failure, ServiceError::InvalidInput(detail) if detail.contains("8080")),
        "{failure:?}"
    );
}

#[tokio::test]
async fn a_local_server_the_developer_runs_never_becomes_a_member() {
    // Any loopback endpoint derives as a shared service, a MinIO or a
    // Typesense the developer runs included. Under Fadogen's member the
    // first would lose its endpoint and the second its key: only the
    // `.env` that carries Fadogen's own credentials names a service a
    // pod may carry (ADR 0025).
    let (_dir, pool, reference_dir) = setup().await;
    php_repo::set_default_php_version(&pool, "8.4")
        .await
        .unwrap();
    let project = create_project(&pool, "ownservers", "8.4", None).await;
    write_env(
        "ownservers",
        "SCOUT_DRIVER=typesense\nTYPESENSE_HOST=127.0.0.1\nTYPESENSE_API_KEY=mine\n\
         AWS_ENDPOINT=http://127.0.0.1:9000\nAWS_ACCESS_KEY_ID=minioadmin\n",
    );

    let pod = resolve_project_pod(
        &pool,
        &php_root(&reference_dir),
        &reference_dir,
        &project.id,
        true,
        None,
        no_shared_build(),
    )
    .await
    .unwrap();
    assert_eq!(pod.typesense_member, None);
    assert_eq!(pod.garage_member, None);
    // Still joined on the gateway, as before.
    assert!(pod.typesense);
    assert!(pod.s3_endpoint.is_some());
    let asked = undeposited_shared_use(&pool, &reference_dir, &project.id)
        .await
        .unwrap();
    assert!(!asked.any(), "nothing to ask the platform about");
}
