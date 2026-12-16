use super::*;

#[tokio::test]
async fn a_single_resolution_of_a_missing_tree_is_an_error_not_a_skip() {
    // The bulk resolution skips a stale row so one broken project cannot
    // block a whole switch; the toggle targets that very project, so the
    // same condition must surface as an error the user can read.
    let (_dir, pool, reference_dir) = setup().await;
    php_repo::set_default_php_version(&pool, "8.4")
        .await
        .unwrap();
    let ghost = create_project(&pool, "solo-ghost", "8.4", None).await;
    std::fs::remove_dir_all(&ghost.path).unwrap();

    let err = resolve_project_pod(
        &pool,
        &php_root(&reference_dir),
        &reference_dir,
        &ghost.id,
        true,
        None,
        NativeBuilds::all_served(),
    )
    .await
    .expect_err("a missing tree refuses the single resolution");
    assert!(matches!(err, ServiceError::InvalidInput(d) if d.contains("solo-ghost")));
}

#[tokio::test]
async fn a_php_version_without_frankenphp_image_is_refused_alone() {
    // 8.2 is installable natively but serversideup publishes no
    // FrankenPHP variant for it: that project alone is refused, with a
    // clear error under its id, and every other pod still resolves and
    // runs (ADR 0025).
    let (_dir, pool, reference_dir) = setup().await;
    php_repo::set_default_php_version(&pool, "8.4")
        .await
        .unwrap();
    let legacy = create_project(&pool, "legacy", "8.2", None).await;
    create_project(&pool, "modern", "8.4", None).await;

    let resolved = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
        .await
        .expect("the loop survives one project's refusal");

    assert_eq!(
        resolved
            .pods
            .iter()
            .map(|pod| pod.slug.as_str())
            .collect::<Vec<_>>(),
        ["modern"],
        "every other pod still resolves"
    );
    let (refused_id, failure) = resolved
        .refused
        .first()
        .expect("the refusal is recorded under its project");
    assert_eq!(refused_id, &legacy.id);
    assert!(matches!(
        failure,
        ServiceError::NoFrankenphpImage { name, version }
            if name == "legacy" && version == "8.2"
    ));
}

#[tokio::test]
async fn an_unreadable_reference_copy_refuses_its_project_alone() {
    // The reference copy is the source of truth for the desired state:
    // treating a read failure as never-deposited would re-derive the
    // state and silently rewrite the copy. Only NotFound means that.
    let (_dir, pool, reference_dir) = setup().await;
    php_repo::set_default_php_version(&pool, "8.4")
        .await
        .unwrap();
    create_project(&pool, "myapp", "8.4", None).await;
    // A directory under the pod file's name: readable as a path, not as
    // a file, any error but NotFound must surface.
    std::fs::create_dir(reference_dir.join("fadogen-myapp.pod")).unwrap();

    let resolved = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
        .await
        .expect("the loop survives one project's refusal");
    assert!(resolved.pods.is_empty());
    let (_, failure) = resolved.refused.first().expect("refusal recorded");
    assert!(matches!(failure, ServiceError::InitFailed(d) if d.contains("fadogen-myapp.pod")));
}

#[tokio::test]
async fn a_project_whose_tree_is_missing_is_skipped_not_blocking() {
    // A stale database row must not block the whole switch, and the
    // probe must never receive a dead path (it would recreate the
    // directory through the bind mount).
    let (_dir, pool, reference_dir) = setup().await;
    php_repo::set_default_php_version(&pool, "8.4")
        .await
        .unwrap();
    create_project(&pool, "alive", "8.4", None).await;
    let ghost = create_project(&pool, "ghost", "8.4", None).await;
    std::fs::remove_dir_all(&ghost.path).unwrap();

    let pods = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
        .await
        .unwrap()
        .pods;
    assert_eq!(pods.len(), 1);
    assert_eq!(pods[0].slug, "alive");
}

#[tokio::test]
async fn a_never_deposited_project_without_a_gesture_is_not_resolved() {
    // The bulk resolution never first-deposits a pod no gesture asked
    // for: the desired state of a never-deposited project comes from a
    // user gesture (ADR 0017), and no port is allocated behind the
    // user's back.
    let (_dir, pool, reference_dir) = setup().await;
    php_repo::set_default_php_version(&pool, "8.4")
        .await
        .unwrap();
    let deposited = create_project(&pool, "deposited", "8.4", None).await;
    let fresh = create_project(&pool, "fresh", "8.4", None).await;
    // An explicit OFF gesture on a copy-less project: the durable flag
    // is the latest intent, and nothing is owed for it.
    SqliteProjectRepository::new(pool.clone())
        .set_container_born_on(&fresh.id, false)
        .await
        .unwrap();
    std::fs::write(
        reference_dir.join("fadogen-deposited.pod"),
        format!(
            "# FadogenProject={}\n[Pod]\nPodName=fadogen-deposited\n\n[Install]\nWantedBy=default.target\n",
            volume_key(&deposited.id).unwrap()
        ),
    )
    .unwrap();

    let pods = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
        .await
        .unwrap()
        .pods;
    assert_eq!(pods.len(), 1);
    assert_eq!(pods[0].slug, "deposited");
    assert!(pods[0].enabled);
    // The fresh project got no port allocated.
    let fresh = SqliteProjectRepository::new(pool.clone())
        .get_by_id(&fresh.id)
        .await
        .unwrap();
    assert_eq!(fresh.container_port, None);
}

#[tokio::test]
async fn an_unusable_local_url_surfaces_as_an_error_not_a_panic() {
    // The emitter asserts slug shell-safety in every build; database
    // content must be validated before it reaches that assertion.
    let (_dir, pool, reference_dir) = setup().await;
    php_repo::set_default_php_version(&pool, "8.4")
        .await
        .unwrap();
    SqliteProjectRepository::new(pool.clone())
        .create(
            CreateProjectRequest {
                name: "weird".into(),
                path: existing_project_path("weird"),
                watched_directory_id: None,
                mode: DevMode::Container,
                container_born_on: false,
                octane: false,
            },
            "https://Weird_Url.example.com",
            "8.4",
        )
        .await
        .unwrap();

    let resolved = resolve_project_pods(&pool, &reference_dir, &php_root(&reference_dir))
        .await
        .expect("the loop survives one project's refusal");
    assert!(resolved.pods.is_empty());
    let (_, failure) = resolved.refused.first().expect("refusal recorded");
    assert!(matches!(failure, ServiceError::InvalidInput(d) if d.contains("local URL")));
}
